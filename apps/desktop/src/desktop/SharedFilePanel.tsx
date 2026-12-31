import { useState } from 'react';
import { formatBytes } from '../lib/format';
import type { SharedFileHostView } from '../lib/desktop';
import { Banner } from './Banner';

interface SharedFilePanelProps {
  files: SharedFileHostView[];
  busy: boolean;
  onAdd: () => void;
  onRemove: (id: string) => void;
}

export function SharedFilePanel({ files, busy, onAdd, onRemove }: SharedFilePanelProps) {
  const [dragActive, setDragActive] = useState(false);

  return (
    <section
      className={`card p-6 transition-colors ${dragActive ? 'border-brand-500 bg-brand-50' : ''}`}
      onDragOver={(event) => {
        event.preventDefault();
        setDragActive(true);
      }}
      onDragLeave={() => setDragActive(false)}
      onDrop={() => setDragActive(false)}
    >
      <div className="flex items-center justify-between gap-3">
        <div>
          <h2 className="text-base font-semibold">Shared files</h2>
          <p className="text-xs text-ink-500">
            Only the files you add here are visible to phones. Drop files on this panel or use the
            button.
          </p>
        </div>
        <button type="button" className="btn-primary shrink-0" disabled={busy} onClick={onAdd}>
          Add files…
        </button>
      </div>

      {files.length === 0 ? (
        <div className="mt-4">
          <Banner tone="info" title="No files shared yet">
            Phones can still send files to this laptop. Add files to let them download from you.
          </Banner>
        </div>
      ) : (
        <ul className="mt-4 divide-y divide-ink-100">
          {files.map((file) => (
            <li key={file.id} className="flex items-center justify-between gap-3 py-2">
              <div className="min-w-0">
                <p className="truncate text-sm font-medium" title={file.name}>
                  {file.name}
                </p>
                <p className="truncate font-mono text-[11px] text-ink-500" title={file.path}>
                  {file.path}
                </p>
              </div>
              <div className="flex shrink-0 items-center gap-2">
                <span className="text-xs text-ink-500">{formatBytes(file.size_bytes)}</span>
                <button
                  type="button"
                  className="btn-ghost px-2 text-xs text-red-700"
                  disabled={busy}
                  onClick={() => onRemove(file.id)}
                >
                  Remove
                </button>
              </div>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
