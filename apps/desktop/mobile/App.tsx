import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ApiError, BitFastClient } from '../src/lib/api';
import {
  clearHashWithoutReload,
  getDeviceKey,
  getDeviceName,
  guessPlatform,
  pairingCodeFromHash,
  setDeviceName,
} from '../src/lib/device';
import type { SessionDescription } from '../src/lib/types';
import { Banner } from './components/Banner';
import { PairingScreen } from './components/PairingScreen';
import { PendingScreen } from './components/PendingScreen';
import { SessionScreen } from './components/SessionScreen';

type Phase = 'loading' | 'pairing' | 'pending' | 'ready' | 'error' | 'stopped';

const POLL_MS = 2000;

export function App() {
  const client = useMemo(() => new BitFastClient(), []);
  const [phase, setPhase] = useState<Phase>('loading');
  const [session, setSession] = useState<SessionDescription | null>(null);
  const [requestId, setRequestId] = useState<string | null>(null);
  const [hostName, setHostName] = useState('Bit-Fast host');
  const [message, setMessage] = useState<string | null>(null);
  const [deviceName, setDeviceNameState] = useState(getDeviceName());
  const bootstrapped = useRef(false);

  const loadSession = useCallback(async () => {
    const description = await client.session();
    setSession(description);
    setHostName(description.host_name);
    setPhase('ready');
    setMessage(null);
    clearHashWithoutReload();
  }, [client]);

  const pair = useCallback(
    async (code: string) => {
      setPhase('pending');
      setMessage(null);
      try {
        const response = await client.pair({
          code,
          device_key: getDeviceKey(),
          device_name: deviceName,
          platform: guessPlatform(),
        });
        setHostName(response.host_name);
        if (response.approved) {
          await loadSession();
        } else {
          setRequestId(response.request_id);
        }
      } catch (error) {
        setRequestId(null);
        setPhase('error');
        setMessage(describe(error));
      }
    },
    [client, deviceName, loadSession],
  );

  // First load: reuse an approved session cookie if we have one.
  useEffect(() => {
    if (bootstrapped.current) return;
    bootstrapped.current = true;
    void (async () => {
      try {
        await loadSession();
      } catch (error) {
        const code = pairingCodeFromHash(globalThis.location?.hash ?? '');
        if (error instanceof ApiError && error.code === 'session_stopped') {
          setPhase('stopped');
          setMessage(error.message);
          return;
        }
        if (code) {
          await pair(code);
        } else {
          setPhase('pairing');
        }
      }
    })();
  }, [loadSession, pair]);

  // Wait for the laptop to approve this device.
  useEffect(() => {
    if (phase !== 'pending' || !requestId) return;
    let cancelled = false;
    const timer = setInterval(() => {
      void (async () => {
        try {
          const response = await client.pairStatus(requestId);
          if (cancelled) return;
          setHostName(response.host_name);
          if (response.approved) {
            clearInterval(timer);
            await loadSession();
          } else if (response.state === 'denied') {
            clearInterval(timer);
            setPhase('error');
            setMessage('The laptop refused this device. Ask the host to scan you in again.');
          } else if (response.state === 'revoked') {
            clearInterval(timer);
            setPhase('error');
            setMessage('This device was removed by the host. Ask for a new QR code.');
          }
        } catch (error) {
          if (cancelled) return;
          clearInterval(timer);
          setPhase('error');
          setMessage(describe(error));
        }
      })();
    }, POLL_MS);

    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, [client, loadSession, phase, requestId]);

  if (phase === 'loading') {
    return (
      <main className="mx-auto flex min-h-screen max-w-md items-center justify-center p-6">
        <p className="text-sm text-ink-500" role="status" aria-live="polite">
          Connecting to the laptop…
        </p>
      </main>
    );
  }

  if (phase === 'ready' && session) {
    return (
      <SessionScreen
        client={client}
        session={session}
        hostName={hostName}
        onSessionEnded={(endedMessage) => {
          setMessage(endedMessage);
          setPhase('stopped');
        }}
      />
    );
  }

  return (
    <main className="mx-auto flex min-h-screen max-w-md flex-col gap-4 p-5">
      <header className="pt-4">
        <h1 className="text-2xl font-bold tracking-tight">Bit-Fast</h1>
        <p className="text-sm text-ink-500">Direct transfer over your local network</p>
      </header>

      {phase === 'stopped' ? (
        <Banner tone="error" title="Session ended or stopped" live="assertive">
          <p>{message}</p>
          <p className="mt-2">Ask the host to start a new session, then scan the new QR code.</p>
        </Banner>
      ) : null}

      {phase === 'error' ? (
        <Banner tone="error" title="Could not connect" live="assertive">
          <p>{message}</p>
          <button type="button" className="btn-secondary mt-3 w-full" onClick={() => setPhase('pairing')}>
            Try another pairing code
          </button>
        </Banner>
      ) : null}

      {phase === 'pending' ? (
        <PendingScreen
          hostName={hostName}
          deviceName={deviceName}
          onDeviceNameChange={(name) => {
            setDeviceNameState(name);
            setDeviceName(name);
          }}
        />
      ) : null}

      {phase === 'pairing' ? (
        <PairingScreen
          deviceName={deviceName}
          onDeviceNameChange={(name) => {
            setDeviceNameState(name);
            setDeviceName(name);
          }}
          onSubmit={(code) => void pair(code)}
          error={message}
        />
      ) : null}

      <footer className="mt-auto pt-6 text-xs leading-relaxed text-ink-500">
        <p>
          Bit-Fast talks straight to your laptop on this Wi-Fi network. Nothing is uploaded to
          the internet, and there are no accounts or trackers.
        </p>
        <p className="mt-2">
          This page is served over plain HTTP on the local network: the traffic between this
          phone and the laptop is <strong>not encrypted</strong>. Use it only on a network you
          trust.
        </p>
      </footer>
    </main>
  );
}

function describe(error: unknown): string {
  if (error instanceof ApiError) return error.message;
  if (error instanceof Error) return error.message;
  return 'Something went wrong. Try again.';
}
