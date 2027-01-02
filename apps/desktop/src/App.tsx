import { useCallback, useEffect, useRef, useState } from 'react';
import { open } from '@tauri-apps/plugin-dialog';
import {
  desktopApi,
  describeInvokeError,
  onHostEvent,
  type DefaultPaths,
  type HostSnapshot,
  type LanAddress,
  type ProgressSnapshot,
  type SessionInfo,
} from './lib/desktop';
import { SecurityNotice } from './desktop/SecurityNotice';
import { SetupScreen } from './desktop/SetupScreen';
import { ActiveSession } from './desktop/ActiveSession';
import { DevicePanel } from './desktop/DevicePanel';
import { SharedFilePanel } from './desktop/SharedFilePanel';
import { TransferPanel } from './desktop/TransferPanel';
import { Banner } from './desktop/Banner';

export function App() {
  const [addresses, setAddresses] = useState<LanAddress[]>([]);
  const [paths, setPaths] = useState<DefaultPaths | null>(null);
  const [snapshot, setSnapshot] = useState<HostSnapshot | null>(null);
  const [info, setInfo] = useState<SessionInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<Record<string, ProgressSnapshot>>({});
  const [loading, setLoading] = useState(true);
  const refreshTimer = useRef<number | undefined>(undefined);

  const refresh = useCallback(async () => {
    try {
      const [nextSnapshot, nextInfo] = await Promise.all([
        desktopApi.snapshot(),
        desktopApi.sessionInfo(),
      ]);
      setSnapshot(nextSnapshot);
      setInfo(nextInfo);
    } catch (err) {
      setError(describeInvokeError(err));
    }
  }, []);

  const scheduleRefresh = useCallback(() => {
    window.clearTimeout(refreshTimer.current);
    refreshTimer.current = window.setTimeout(() => void refresh(), 120);
  }, [refresh]);

  useEffect(() => {
    void (async () => {
      try {
        const [nextAddresses, nextPaths] = await Promise.all([
          desktopApi.listNetworkAddresses(),
          desktopApi.defaultPaths(),
        ]);
        setAddresses(nextAddresses);
        setPaths(nextPaths);
        await refresh();
      } catch (err) {
        setError(describeInvokeError(err));
      } finally {
        setLoading(false);
      }
    })();

    let unlisten: (() => void) | undefined;
    void onHostEvent((event) => {
      if (event.type === 'progress') {
        const snapshot = event.snapshot;
        setProgress((current) => ({ ...current, [snapshot.transfer_id]: snapshot }));
      }
      scheduleRefresh();
    })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {
        // Without the event bridge the UI still refreshes after each action.
      });

    return () => {
      window.clearTimeout(refreshTimer.current);
      unlisten?.();
    };
  }, [refresh, scheduleRefresh]);

  // Events can be missed (a lagged bus, a restarted bridge, a watchdog stop on a
  // machine that slept), so reconcile with the backend on a slow timer as well.
  // This is what keeps a dead session from leaving live-looking controls behind.
  useEffect(() => {
    const timer = window.setInterval(() => void refresh(), 3000);
    return () => window.clearInterval(timer);
  }, [refresh]);

  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (err) {
      setError(describeInvokeError(err));
    } finally {
      setBusy(false);
      scheduleRefresh();
    }
  };

  const startSession = (
    bindIp: string,
    port: number,
    hostName: string,
    incomingDir: string,
    autoAccept: boolean,
    nativeTls: boolean,
  ) =>
    run(async () => {
      const session = await desktopApi.startSession({
        bind_ip: bindIp,
        port,
        host_name: hostName,
        incoming_dir: incomingDir,
        auto_accept_uploads: autoAccept,
        native_tls: nativeTls,
      });
      setInfo(session);
      await refresh();
    });

  const stopSession = () =>
    run(async () => {
      await desktopApi.stopSession();
      setInfo(null);
      await refresh();
    });

  const addFiles = () =>
    run(async () => {
      const selection = await open({
        multiple: true,
        directory: false,
        title: 'Select files to share with your phone',
      });
      if (!selection) return;
      const list = Array.isArray(selection) ? selection : [selection];
      const files = list.filter((entry): entry is string => typeof entry === 'string');
      if (files.length === 0) return;
      const report = await desktopApi.shareFiles(files);
      if (report.errors.length > 0) {
        setError(`Some files were not shared: ${report.errors.join('; ')}`);
      }
    });

  const chooseIncomingDir = async (): Promise<string | null> => {
    const selection = await open({ directory: true, multiple: false, title: 'Choose the incoming folder' });
    return typeof selection === 'string' ? selection : null;
  };

  const running = snapshot?.running ?? false;

  return (
    <div className="min-h-screen bg-ink-50">
      <header className="border-b border-ink-200 bg-white">
        <div className="mx-auto flex max-w-6xl items-center justify-between gap-4 px-6 py-4">
          <div className="flex items-center gap-3">
            <div
              className="flex h-10 w-10 items-center justify-center rounded-xl bg-brand-600 text-lg font-black text-white"
              aria-hidden="true"
            >
              BF
            </div>
            <div>
              <h1 className="text-lg font-bold leading-tight">Bit-Fast</h1>
              <p className="text-xs text-ink-500">Direct file transfer on your local network</p>
            </div>
          </div>
          <div className="flex items-center gap-3">
            <span
              className={`chip ${
                running ? 'bg-brand-100 text-brand-800' : 'bg-ink-100 text-ink-600'
              }`}
            >
              {running ? 'Sharing is on' : 'Sharing is off'}
            </span>
            {running ? (
              <button type="button" className="btn-danger" onClick={() => void stopSession()} disabled={busy}>
                Stop sharing
              </button>
            ) : null}
          </div>
        </div>
      </header>

      <main className="mx-auto flex max-w-6xl flex-col gap-5 px-6 py-6">
        {error ? (
          <Banner tone="error" title="Something went wrong" live="assertive">
            {error}
          </Banner>
        ) : null}

        <SecurityNotice />

        {loading ? (
          <p className="text-sm text-ink-500" role="status">
            Loading…
          </p>
        ) : running && info ? (
          <div className="grid gap-5 lg:grid-cols-[minmax(0,380px)_minmax(0,1fr)]">
            <div className="flex flex-col gap-5">
              <ActiveSession
                info={info}
                autoAcceptUploads={snapshot?.auto_accept_uploads ?? false}
                busy={busy}
                onRefreshCode={() => run(async () => setInfo(await desktopApi.refreshPairingCode()))}
                onToggleAutoAccept={(enabled) =>
                  run(async () => {
                    await desktopApi.setAutoAcceptUploads(enabled);
                  })
                }
                onOpenFolder={() => run(async () => desktopApi.openIncomingFolder())}
                onStop={() => void stopSession()}
              />
              <DevicePanel
                devices={snapshot?.devices ?? []}
                busy={busy}
                onApprove={(id, canUpload, canDownload) =>
                  run(async () => {
                    await desktopApi.approveDevice(id, canUpload, canDownload);
                  })
                }
                onDeny={(id) => run(async () => desktopApi.denyDevice(id))}
                onRevoke={(id) => run(async () => desktopApi.revokeDevice(id))}
                onPermissions={(id, canUpload, canDownload) =>
                  run(async () => {
                    await desktopApi.setDevicePermissions(id, canUpload, canDownload);
                  })
                }
              />
            </div>

            <div className="flex flex-col gap-5">
              <SharedFilePanel
                files={snapshot?.shared_files ?? []}
                busy={busy}
                onAdd={() => void addFiles()}
                onRemove={(id) => run(async () => desktopApi.removeSharedFile(id))}
              />
              <TransferPanel
                uploads={snapshot?.uploads ?? []}
                progress={progress}
                stagedBytes={snapshot?.staged_bytes ?? 0}
                incomingDir={snapshot?.incoming_dir ?? info.incoming_dir}
                busy={busy}
                onApprove={(id) => run(async () => desktopApi.approveUpload(id))}
                onDecline={(id) => run(async () => desktopApi.declineUpload(id))}
                onCancel={(id) => run(async () => desktopApi.cancelUpload(id))}
                onOpenFolder={() => run(async () => desktopApi.openIncomingFolder())}
              />
            </div>
          </div>
        ) : (
          <SetupScreen
            addresses={addresses}
            defaultIncomingDir={paths?.incoming_dir ?? ''}
            busy={busy}
            onStart={startSession}
            onChooseFolder={chooseIncomingDir}
          />
        )}
      </main>

      <footer className="mx-auto max-w-6xl px-6 pb-8 text-xs leading-relaxed text-ink-500">
        <p>
          Bit-Fast never uploads your files to a server, never opens a port on your router and
          never talks to a third party. It only listens while you are sharing, on the address you
          choose.
        </p>
      </footer>
    </div>
  );
}
