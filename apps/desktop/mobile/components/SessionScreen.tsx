import { useCallback, useEffect, useRef, useState } from 'react';
import { awaitingApproval, sessionEnded } from '../../src/lib/api';
import type { BitFastClient } from '../../src/lib/api';
import type { SessionDescription } from '../../src/lib/types';
import { UploadEngine, type JobView } from '../../src/lib/uploader';
import { Banner } from './Banner';
import { ReceiveTab } from './ReceiveTab';
import { SendTab } from './SendTab';

type Tab = 'receive' | 'send';

interface SessionScreenProps {
  client: BitFastClient;
  session: SessionDescription;
  hostName: string;
  /**
   * Called when the host's sharing session is gone for good (HTTP 410). The
   * host's staging file survives, so re-selecting the same file after pairing
   * with the new session resumes it — the resume key is name|size|lastModified.
   */
  onSessionEnded: (message: string) => void;
}

/** Shown when the session really is over (410 session_stopped). */
const SESSION_ENDED_MESSAGE =
  'The laptop stopped sharing, or the pairing expired. Anything in progress is paused — nothing on disk is lost.';

/** States that still hold a request open. */
const ACTIVE_STATES = ['queued', 'uploading', 'awaiting_approval', 'verifying'] as const;

export function SessionScreen({ client, session, hostName, onSessionEnded }: SessionScreenProps) {
  const [tab, setTab] = useState<Tab>(session.device.can_download ? 'receive' : 'send');
  const [jobs, setJobs] = useState<JobView[]>([]);
  const [backgrounded, setBackgrounded] = useState(false);
  const [resumeHint, setResumeHint] = useState(false);
  const [engine] = useState(
    () =>
      new UploadEngine({
        client,
        chunkSize: session.chunk_size,
        onChange: (next) => setJobs(next),
      }),
  );
  const pausedBefore = useRef(false);
  const [awaitingHost, setAwaitingHost] = useState(false);
  const [unreachable, setUnreachable] = useState(false);
  const ended = useRef(false);

  const pauseActiveJobs = useCallback(() => {
    for (const job of engine.snapshot()) {
      if ((ACTIVE_STATES as readonly string[]).includes(job.state)) engine.pause(job.key);
    }
  }, [engine]);

  /**
   * Ask the host whether this session still exists and this device is still
   * approved. 410 means the session ended; 401 means only the approval is
   * missing (the session may be fine) — those are very different messages.
   */
  const checkSession = useCallback(async () => {
    if (ended.current) return;
    try {
      await client.session();
      setAwaitingHost(false);
      setUnreachable(false);
    } catch (error) {
      if (sessionEnded(error)) {
        ended.current = true;
        pauseActiveJobs();
        onSessionEnded(SESSION_ENDED_MESSAGE);
        return;
      }
      if (awaitingApproval(error)) {
        pauseActiveJobs();
        setAwaitingHost(true);
        setUnreachable(false);
        return;
      }
      // A dropped connection is not a session decision — say so and keep going.
      setUnreachable(true);
    }
  }, [client, onSessionEnded, pauseActiveJobs]);

  useEffect(() => {
    const timer = window.setInterval(() => void checkSession(), 5000);
    const onVisible = () => {
      if (document.visibilityState === 'visible') void checkSession();
    };
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', onVisible);
    };
  }, [checkSession]);

  // Mobile browsers suspend (or throttle) background pages. Say so instead of
  // promising that the transfer keeps running behind other apps.
  useEffect(() => {
    const onVisibility = () => {
      const hidden = document.visibilityState === 'hidden';
      setBackgrounded(hidden);
      if (hidden) {
        pausedBefore.current = engine.hasActiveJobs();
      } else if (pausedBefore.current) {
        const stalled = engine
          .snapshot()
          .some((job) => job.state === 'paused' || job.state === 'failed');
        setResumeHint(stalled);
        pausedBefore.current = false;
      }
    };
    document.addEventListener('visibilitychange', onVisibility);
    return () => document.removeEventListener('visibilitychange', onVisibility);
  }, [engine]);

  return (
    <div className="mx-auto flex min-h-screen max-w-md flex-col">
      <header className="sticky top-0 z-10 border-b border-ink-200 bg-white/95 px-5 py-3 backdrop-blur">
        <div className="flex items-center justify-between gap-3">
          <div>
            <p className="text-lg font-bold leading-tight">Bit-Fast</p>
            <p className="text-xs text-ink-500">
              Connected to <span className="font-semibold text-ink-700">{hostName}</span>
            </p>
          </div>
          <div className="flex flex-col items-end gap-1">
            <span className="chip bg-brand-100 text-brand-800">Approved</span>
            <span className="chip bg-amber-100 text-amber-900">HTTP · unencrypted</span>
          </div>
        </div>
      </header>

      <div className="flex gap-2 px-5 pt-4" role="tablist" aria-label="Transfer direction">
        <button
          type="button"
          role="tab"
          id="tab-receive"
          aria-selected={tab === 'receive'}
          aria-controls="panel-receive"
          disabled={!session.device.can_download}
          className={`flex-1 rounded-xl px-3 py-3 text-sm font-semibold transition-colors ${
            tab === 'receive'
              ? 'bg-brand-600 text-white'
              : 'border border-ink-200 bg-white text-ink-700'
          } disabled:opacity-40`}
          onClick={() => setTab('receive')}
        >
          Receive
        </button>
        <button
          type="button"
          role="tab"
          id="tab-send"
          aria-selected={tab === 'send'}
          aria-controls="panel-send"
          disabled={!session.device.can_upload}
          className={`flex-1 rounded-xl px-3 py-3 text-sm font-semibold transition-colors ${
            tab === 'send'
              ? 'bg-brand-600 text-white'
              : 'border border-ink-200 bg-white text-ink-700'
          } disabled:opacity-40`}
          onClick={() => setTab('send')}
        >
          Send
        </button>
      </div>

      <main className="flex-1 px-5 py-4">
        {awaitingHost ? (
          <div className="mb-4">
            <Banner tone="warning" title="Awaiting host approval" live="assertive">
              <p>
                The laptop has not approved this device for the current session. Transfers are
                paused and nothing is lost — resumable uploads continue once the host approves
                this device again.
              </p>
              <button
                type="button"
                className="btn-secondary mt-2 w-full"
                onClick={() => void checkSession()}
              >
                Check again
              </button>
            </Banner>
          </div>
        ) : null}

        {unreachable && !awaitingHost ? (
          <div className="mb-4">
            <Banner tone="error" title="Cannot reach the laptop" live="polite">
              <p>
                Nothing is lost: keep this page open and check that the laptop is still sharing on
                the same Wi-Fi network.
              </p>
              <button
                type="button"
                className="btn-secondary mt-2 w-full"
                onClick={() => void checkSession()}
              >
                Try again
              </button>
            </Banner>
          </div>
        ) : null}

        {backgrounded ? (
          <div className="mb-4">
            <Banner tone="warning" title="This page is in the background">
              Phones may pause web transfers while the browser is not on screen. Keep Bit-Fast in
              the foreground for the fastest, most reliable transfer.
            </Banner>
          </div>
        ) : null}

        {resumeHint ? (
          <div className="mb-4">
            <Banner tone="warning" title="A transfer stopped while you were away" live="polite">
              <p>The connection was interrupted. Tap Resume on the file below to continue where it left off.</p>
              <button
                type="button"
                className="btn-secondary mt-2 w-full"
                onClick={() => {
                  setResumeHint(false);
                  void engine.startAll();
                }}
              >
                Resume transfers
              </button>
            </Banner>
          </div>
        ) : null}

        {tab === 'receive' ? (
          <section id="panel-receive" role="tabpanel" aria-labelledby="tab-receive">
            <ReceiveTab client={client} enabled={session.device.can_download} />
          </section>
        ) : (
          <section id="panel-send" role="tabpanel" aria-labelledby="tab-send">
            <SendTab
              client={client}
              engine={engine}
              jobs={jobs}
              enabled={session.device.can_upload}
              chunkSize={session.chunk_size}
              maxUploadBytes={session.max_upload_bytes}
            />
          </section>
        )}
      </main>

      <footer className="px-5 pb-6 pt-2 text-xs leading-relaxed text-ink-500">
        <p>
          Traffic goes straight from this phone to the laptop over your local network. It is not
          encrypted (plain HTTP), so avoid sensitive files on public Wi-Fi.
        </p>
        <p className="mt-2">
          Uploads can pause when your phone locks the screen or you switch apps. Nothing is lost:
          reopen this page and choose the same file to resume.
        </p>
      </footer>
    </div>
  );
}
