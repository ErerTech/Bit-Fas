import { useEffect, useState } from 'react';
import type { LanAddress } from '../lib/desktop';
import { Banner } from './Banner';

interface SetupScreenProps {
  addresses: LanAddress[];
  defaultIncomingDir: string;
  busy: boolean;
  onStart: (
    bindIp: string,
    port: number,
    hostName: string,
    incomingDir: string,
    autoAccept: boolean,
    nativeTls: boolean,
  ) => void;
  onChooseFolder: () => Promise<string | null>;
}

const DEFAULT_PORT = 47823;

export function SetupScreen({
  addresses,
  defaultIncomingDir,
  busy,
  onStart,
  onChooseFolder,
}: SetupScreenProps) {
  const firstPrivate = addresses.find((address) => address.is_private) ?? addresses[0];
  const [bindIp, setBindIp] = useState(firstPrivate?.ip ?? '127.0.0.1');
  const [port, setPort] = useState(String(DEFAULT_PORT));
  const [hostName, setHostName] = useState('Bit-Fast host');
  const [incomingDir, setIncomingDir] = useState(defaultIncomingDir);
  const [autoAccept, setAutoAccept] = useState(false);
  const [nativeTls, setNativeTls] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  useEffect(() => {
    if (!incomingDir && defaultIncomingDir) setIncomingDir(defaultIncomingDir);
  }, [defaultIncomingDir, incomingDir]);

  const selected = addresses.find((address) => address.ip === bindIp);
  const isLoopback = bindIp.startsWith('127.');

  const submit = () => {
    const parsed = Number.parseInt(port, 10);
    if (!Number.isFinite(parsed) || parsed < 1024 || parsed > 65535) {
      setProblem('Choose a port between 1024 and 65535.');
      return;
    }
    if (!hostName.trim()) {
      setProblem('Give the session a name so you recognise it on your phone.');
      return;
    }
    if (!incomingDir.trim()) {
      setProblem('Choose where received files should be saved.');
      return;
    }
    setProblem(null);
    onStart(bindIp, parsed, hostName.trim(), incomingDir.trim(), autoAccept, nativeTls);
  };

  return (
    <div className="grid gap-5 lg:grid-cols-[minmax(0,1fr)_minmax(0,380px)]">
      <section className="card p-6">
        <h2 className="text-lg font-semibold">Start a sharing session</h2>
        <p className="mt-1 text-sm text-ink-600">
          Pick the local address your phone can reach. Nothing is exposed to the internet, and the
          server only runs while you keep this session on.
        </p>

        <fieldset className="mt-5">
          <legend className="label">Network address</legend>
          <div className="mt-2 flex flex-col gap-2">
            {addresses.length === 0 ? (
              <Banner tone="warning" title="No network address found">
                Connect to your Wi-Fi or Ethernet network, then reopen Bit-Fast.
              </Banner>
            ) : (
              addresses.map((address) => (
                <label
                  key={`${address.ip}-${address.interface}`}
                  className={`flex cursor-pointer items-center justify-between gap-3 rounded-xl border p-3 text-sm ${
                    bindIp === address.ip
                      ? 'border-brand-500 bg-brand-50'
                      : 'border-ink-200 bg-white'
                  }`}
                >
                  <span className="flex items-center gap-3">
                    <input
                      type="radio"
                      name="bind-ip"
                      value={address.ip}
                      checked={bindIp === address.ip}
                      onChange={() => setBindIp(address.ip)}
                      className="h-4 w-4 accent-brand-600"
                    />
                    <span>
                      <span className="font-mono font-semibold">{address.ip}</span>
                      <span className="ml-2 text-xs text-ink-500">{address.interface}</span>
                    </span>
                  </span>
                  <span
                    className={`chip ${
                      address.is_private ? 'bg-brand-100 text-brand-800' : 'bg-ink-100 text-ink-600'
                    }`}
                  >
                    {address.is_private ? 'private LAN' : 'check network'}
                  </span>
                </label>
              ))
            )}
          </div>
          {isLoopback ? (
            <p className="mt-2 text-xs text-amber-800">
              A phone cannot reach a loopback address. Choose your Wi-Fi or Ethernet address.
            </p>
          ) : null}
        </fieldset>

        <div className="mt-5 grid gap-4 sm:grid-cols-2">
          <div>
            <label className="label" htmlFor="host-name">
              Session name
            </label>
            <input
              id="host-name"
              className="input mt-1"
              value={hostName}
              maxLength={48}
              onChange={(event) => setHostName(event.target.value)}
            />
          </div>
          <div>
            <label className="label" htmlFor="port">
              Port
            </label>
            <input
              id="port"
              className="input mt-1 font-mono"
              inputMode="numeric"
              value={port}
              onChange={(event) => setPort(event.target.value.replace(/[^0-9]/g, ''))}
            />
          </div>
        </div>

        <div className="mt-4">
          <label className="label" htmlFor="incoming-dir">
            Save received files to
          </label>
          <div className="mt-1 flex gap-2">
            <input
              id="incoming-dir"
              className="input font-mono text-xs"
              value={incomingDir}
              onChange={(event) => setIncomingDir(event.target.value)}
            />
            <button
              type="button"
              className="btn-secondary shrink-0"
              onClick={() =>
                void onChooseFolder().then((chosen) => {
                  if (chosen) setIncomingDir(chosen);
                })
              }
            >
              Choose…
            </button>
          </div>
        </div>

        <label className="mt-4 flex items-start gap-3 rounded-xl border border-ink-200 p-3 text-sm">
          <input
            type="checkbox"
            className="mt-0.5 h-4 w-4 accent-brand-600"
            checked={autoAccept}
            onChange={(event) => setAutoAccept(event.target.checked)}
          />
          <span>
            <span className="font-semibold">Accept uploads from approved devices automatically</span>
            <span className="mt-1 block text-xs text-ink-500">
              Off by default: you see each file name and size before it is accepted. Even with this
              on, a device must still be approved before it can send anything.
            </span>
          </span>
        </label>

        <label className="mt-3 flex items-start gap-3 rounded-xl border border-ink-200 p-3 text-sm">
          <input
            type="checkbox"
            className="mt-0.5 h-4 w-4 accent-brand-600"
            checked={nativeTls}
            onChange={(event) => setNativeTls(event.target.checked)}
          />
          <span>
            <span className="font-semibold">Serve this session encrypted (TLS 1.3)</span>
            <span className="mt-1 block text-xs text-ink-500">
              For the Bit-Fast mobile app only: the QR carries the certificate fingerprint the app
              pins. Browsers cannot verify a self-signed certificate, so leave this off for
              phone-browser transfers.
            </span>
          </span>
        </label>

        {problem ? (
          <div className="mt-4">
            <Banner tone="error" live="assertive">
              {problem}
            </Banner>
          </div>
        ) : null}

        <button
          type="button"
          className="btn-primary mt-5 w-full"
          disabled={busy || addresses.length === 0 || !selected}
          onClick={submit}
        >
          {busy ? 'Starting…' : 'Start sharing'}
        </button>
      </section>

      <aside className="card p-6">
        <h3 className="text-sm font-semibold">How it works</h3>
        <ol className="mt-3 flex list-decimal flex-col gap-3 pl-5 text-sm text-ink-600">
          <li>Bit-Fast starts a small web server on this laptop only.</li>
          <li>Your phone scans the QR code and opens the page in Safari or Chrome.</li>
          <li>You approve the phone here, then send or receive files.</li>
          <li>Stopping the session closes the server and invalidates every token.</li>
        </ol>
        <p className="mt-4 text-xs leading-relaxed text-ink-500">
          If your phone cannot open the page, check that both devices are on the same Wi-Fi
          network and that the firewall allows private-network connections for Bit-Fast. The README
          has per-platform firewall steps.
        </p>
      </aside>
    </div>
  );
}
