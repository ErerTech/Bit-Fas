import { useState } from 'react';
import type { DeviceView } from '../lib/desktop';
import { Banner } from './Banner';

interface DevicePanelProps {
  devices: DeviceView[];
  busy: boolean;
  onApprove: (id: string, canUpload: boolean, canDownload: boolean) => void;
  onDeny: (id: string) => void;
  onRevoke: (id: string) => void;
  onPermissions: (id: string, canUpload: boolean, canDownload: boolean) => void;
}

const PLATFORM_LABEL: Record<string, string> = {
  ios: 'iPhone / iPad',
  android: 'Android',
  macos: 'Mac',
  windows: 'Windows',
  linux: 'Linux',
  unknown: 'Unknown device',
};

export function DevicePanel({
  devices,
  busy,
  onApprove,
  onDeny,
  onRevoke,
  onPermissions,
}: DevicePanelProps) {
  const [permissions, setPermissions] = useState<Record<string, { upload: boolean; download: boolean }>>({});

  const permissionFor = (device: DeviceView) =>
    permissions[device.id] ?? { upload: device.can_upload, download: device.can_download };

  const setPermission = (device: DeviceView, key: 'upload' | 'download', value: boolean) =>
    setPermissions((current) => ({
      ...current,
      [device.id]: { ...permissionFor(device), [key]: value },
    }));

  const pending = devices.filter((device) => device.state === 'pending');
  const approved = devices.filter((device) => device.state === 'approved');
  const blocked = devices.filter((device) => device.state === 'denied' || device.state === 'revoked');

  return (
    <section className="card p-6">
      <div className="flex items-center justify-between">
        <h2 className="text-base font-semibold">Devices</h2>
        <span className="chip bg-ink-100 text-ink-700">{approved.length} approved</span>
      </div>

      {pending.length === 0 && approved.length === 0 ? (
        <p className="mt-3 text-sm text-ink-500">
          No phones yet. Scan the QR code with your phone camera to ask for access.
        </p>
      ) : null}

      {pending.length > 0 ? (
        <div className="mt-4">
          <h3 className="label">Waiting for your approval</h3>
          <ul className="mt-2 flex flex-col gap-2">
            {pending.map((device) => {
              const chosen = permissionFor(device);
              return (
                <li key={device.id} className="rounded-xl border border-brand-300 bg-brand-50 p-3">
                  <div className="flex items-center justify-between gap-2">
                    <div>
                      <p className="text-sm font-semibold">{device.name}</p>
                      <p className="text-xs text-ink-600">
                        {PLATFORM_LABEL[device.platform] ?? device.platform}
                      </p>
                    </div>
                    <span className="chip bg-white text-brand-800">new</span>
                  </div>

                  <div className="mt-2 flex flex-wrap gap-4 text-xs text-ink-700">
                    <label className="flex items-center gap-2">
                      <input
                        type="checkbox"
                        className="h-4 w-4 accent-brand-600"
                        checked={chosen.upload}
                        onChange={(event) => setPermission(device, 'upload', event.target.checked)}
                      />
                      Allow sending files to this laptop
                    </label>
                    <label className="flex items-center gap-2">
                      <input
                        type="checkbox"
                        className="h-4 w-4 accent-brand-600"
                        checked={chosen.download}
                        onChange={(event) => setPermission(device, 'download', event.target.checked)}
                      />
                      Allow downloading shared files
                    </label>
                  </div>

                  <div className="mt-3 flex gap-2">
                    <button
                      type="button"
                      className="btn-primary flex-1"
                      disabled={busy}
                      onClick={() => onApprove(device.id, chosen.upload, chosen.download)}
                    >
                      Approve
                    </button>
                    <button
                      type="button"
                      className="btn-danger"
                      disabled={busy}
                      onClick={() => onDeny(device.id)}
                    >
                      Deny
                    </button>
                  </div>
                </li>
              );
            })}
          </ul>
        </div>
      ) : null}

      {approved.length > 0 ? (
        <div className="mt-4">
          <h3 className="label">Approved</h3>
          <ul className="mt-2 flex flex-col gap-2">
            {approved.map((device) => (
              <li key={device.id} className="rounded-xl border border-ink-200 p-3">
                <div className="flex items-center justify-between gap-2">
                  <div>
                    <p className="text-sm font-semibold">{device.name}</p>
                    <p className="text-xs text-ink-500">
                      {PLATFORM_LABEL[device.platform] ?? device.platform}
                      {device.approved_at_ms
                        ? ` · approved ${new Date(device.approved_at_ms).toLocaleTimeString()}`
                        : ''}
                    </p>
                  </div>
                  <button
                    type="button"
                    className="btn-danger px-3 text-xs"
                    disabled={busy}
                    onClick={() => onRevoke(device.id)}
                  >
                    Revoke
                  </button>
                </div>
                <div className="mt-2 flex flex-wrap gap-4 text-xs text-ink-700">
                  <label className="flex items-center gap-2">
                    <input
                      type="checkbox"
                      className="h-4 w-4 accent-brand-600"
                      checked={device.can_upload}
                      onChange={(event) =>
                        onPermissions(device.id, event.target.checked, device.can_download)
                      }
                    />
                    may send files
                  </label>
                  <label className="flex items-center gap-2">
                    <input
                      type="checkbox"
                      className="h-4 w-4 accent-brand-600"
                      checked={device.can_download}
                      onChange={(event) =>
                        onPermissions(device.id, device.can_upload, event.target.checked)
                      }
                    />
                    may download files
                  </label>
                </div>
              </li>
            ))}
          </ul>
        </div>
      ) : null}

      {blocked.length > 0 ? (
        <div className="mt-4">
          <Banner tone="info" title="Blocked this session">
            <ul className="mt-1 space-y-1 text-xs">
              {blocked.map((device) => (
                <li key={device.id}>
                  {device.name} — {device.state} (a new pairing code is required to try again)
                </li>
              ))}
            </ul>
          </Banner>
        </div>
      ) : null}
    </section>
  );
}
