interface PendingScreenProps {
  hostName: string;
  deviceName: string;
  onDeviceNameChange: (name: string) => void;
}

/** Shown while the laptop is deciding whether to approve this device. */
export function PendingScreen({ hostName, deviceName, onDeviceNameChange }: PendingScreenProps) {
  return (
    <div className="card p-5">
      <div className="flex items-center gap-3">
        <span
          className="inline-block h-3 w-3 animate-pulse rounded-full bg-brand-500"
          aria-hidden="true"
        />
        <h2 className="text-base font-semibold">Waiting for approval</h2>
      </div>
      <p className="mt-3 text-sm text-ink-600" role="status" aria-live="polite">
        Approve <strong>{deviceName}</strong> on <strong>{hostName}</strong> to start transferring
        files. Keep this page open — it connects automatically as soon as you are approved.
      </p>

      <label className="label mt-4" htmlFor="pending-device-name">
        Name shown on the laptop
      </label>
      <input
        id="pending-device-name"
        className="input mt-1"
        value={deviceName}
        maxLength={48}
        onChange={(event) => onDeviceNameChange(event.target.value)}
      />

      <p className="mt-4 text-xs text-ink-500">
        If the laptop does not show a request, the pairing code may have expired. Ask the host
        for a new QR code.
      </p>
    </div>
  );
}
