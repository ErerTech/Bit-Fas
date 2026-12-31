import { useState } from 'react';
import { Banner } from './Banner';

interface PairingScreenProps {
  deviceName: string;
  onDeviceNameChange: (name: string) => void;
  onSubmit: (code: string) => void;
  error: string | null;
}

/**
 * Shown when the page was opened by typing the address instead of scanning the
 * QR code, so the pairing code has to be entered by hand.
 */
export function PairingScreen({
  deviceName,
  onDeviceNameChange,
  onSubmit,
  error,
}: PairingScreenProps) {
  const [code, setCode] = useState('');

  return (
    <form
      className="flex flex-col gap-4"
      onSubmit={(event) => {
        event.preventDefault();
        const cleaned = code.replace(/[^a-zA-Z0-9]/g, '').toUpperCase();
        if (cleaned.length >= 6) onSubmit(cleaned);
      }}
    >
      <div className="card p-4">
        <h2 className="text-base font-semibold">Connect to the laptop</h2>
        <p className="mt-1 text-sm text-ink-600">
          Scan the QR code with your camera to connect automatically. If you typed the address
          by hand, enter the pairing code shown on the laptop.
        </p>

        <label className="label mt-4" htmlFor="pairing-code">
          Pairing code
        </label>
        <input
          id="pairing-code"
          className="input mt-1 font-mono text-lg uppercase tracking-widest"
          autoComplete="off"
          autoCapitalize="characters"
          spellCheck={false}
          inputMode="text"
          placeholder="ABCD-EFGH-JKMN"
          value={code}
          onChange={(event) => setCode(event.target.value)}
        />

        <label className="label mt-4" htmlFor="device-name">
          Name shown on the laptop
        </label>
        <input
          id="device-name"
          className="input mt-1"
          value={deviceName}
          maxLength={48}
          onChange={(event) => onDeviceNameChange(event.target.value)}
        />
      </div>

      {error ? (
        <Banner tone="error" title="Could not pair" live="assertive">
          {error}
        </Banner>
      ) : null}

      <button type="submit" className="btn-primary w-full" disabled={code.replace(/\W/g, '').length < 6}>
        Ask the laptop to approve this phone
      </button>

      <p className="text-xs text-ink-500">
        The host must approve this device on the laptop before any file can be sent or received.
      </p>
    </form>
  );
}
