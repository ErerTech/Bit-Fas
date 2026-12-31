// Browser upload engine.
//
// One stream at a time, bounded memory: each chunk is a `Blob` slice of the
// File that the browser hands to the network stack, so the page never holds a
// whole file (and never base64-encodes anything).
//
// Resume works at two levels:
//  * within a session, the host tells us which chunk indexes are still missing;
//  * after a reload or a host restart, the resume key maps to the same upload,
//    so only the missing chunks are re-sent.

import { awaitingApproval, sessionEnded } from './api';
import type { CompleteResponse, UploadView } from './types';

export type JobState =
  | 'queued'
  | 'awaiting_approval'
  | 'uploading'
  | 'paused'
  | 'verifying'
  | 'done'
  | 'failed'
  | 'cancelled'
  | 'declined';

export interface JobView {
  key: string;
  uploadId: string | null;
  name: string;
  sizeBytes: number;
  transferredBytes: number;
  bytesPerSec: number;
  etaSeconds: number | null;
  state: JobState;
  message: string | null;
  checksum: string | null;
  finalName: string | null;
  chunksDone: number;
  chunksTotal: number;
  actionable: boolean;
}

/** The subset of the HTTP client the engine needs (easy to fake in tests). */
export interface UploaderClient {
  createUpload(input: {
    name: string;
    size_bytes: number;
    resume_key?: string;
  }): Promise<UploadView>;
  uploadStatus(uploadId: string): Promise<UploadView>;
  putChunk(
    uploadId: string,
    index: number,
    blob: Blob,
    onProgress?: (loaded: number) => void,
    signal?: AbortSignal,
  ): Promise<UploadView>;
  completeUpload(uploadId: string): Promise<CompleteResponse>;
  cancelUpload(uploadId: string): Promise<UploadView>;
}

export interface EngineOptions {
  client: UploaderClient;
  chunkSize: number;
  onChange: (jobs: JobView[]) => void;
  pollIntervalMs?: number;
  maxRetries?: number;
  speedWindowMs?: number;
  sleep?: (ms: number) => Promise<void>;
  now?: () => number;
}

interface Job {
  key: string;
  file: File;
  resumeKey: string;
  state: JobState;
  uploadId: string | null;
  message: string | null;
  checksum: string | null;
  finalName: string | null;
  serverView: UploadView | null;
  transferredBytes: number;
  chunksDone: number;
  chunksTotal: number;
  samples: Array<{ at: number; bytes: number }>;
  abort: AbortController | null;
  running: boolean;
}

const DEFAULT_POLL_MS = 2000;
const DEFAULT_MAX_RETRIES = 2;
const SPEED_WINDOW_MS = 3000;

export class UploadEngine {
  private readonly jobs = new Map<string, Job>();
  private readonly client: UploaderClient;
  private readonly chunkSize: number;
  private readonly onChange: (jobs: JobView[]) => void;
  private readonly pollIntervalMs: number;
  private readonly maxRetries: number;
  private readonly speedWindowMs: number;
  private readonly now: () => number;
  private readonly sleep: (ms: number) => Promise<void>;

  constructor(options: EngineOptions) {
    this.client = options.client;
    this.chunkSize = options.chunkSize;
    this.onChange = options.onChange;
    this.pollIntervalMs = options.pollIntervalMs ?? DEFAULT_POLL_MS;
    this.maxRetries = options.maxRetries ?? DEFAULT_MAX_RETRIES;
    this.speedWindowMs = options.speedWindowMs ?? SPEED_WINDOW_MS;
    this.now = options.now ?? (() => Date.now());
    this.sleep = options.sleep ?? ((ms) => new Promise((resolve) => setTimeout(resolve, ms)));
  }

  /** Queue files. Nothing is sent until `start`/`startAll` is called. */
  addFiles(files: File[]): JobView[] {
    for (const file of files) {
      const key = jobKey(file);
      if (this.jobs.has(key)) continue;
      this.jobs.set(key, {
        key,
        file,
        resumeKey: `${file.name}|${file.size}|${file.lastModified}`,
        state: 'queued',
        uploadId: null,
        message: null,
        checksum: null,
        finalName: null,
        serverView: null,
        transferredBytes: 0,
        chunksDone: 0,
        chunksTotal: Math.max(1, Math.ceil(file.size / this.chunkSize)),
        samples: [],
        abort: null,
        running: false,
      });
    }
    this.emit();
    return this.snapshot();
  }

  snapshot(): JobView[] {
    return [...this.jobs.values()].map((job) => this.view(job));
  }

  hasActiveJobs(): boolean {
    return [...this.jobs.values()].some(
      (job) => job.state === 'uploading' || job.state === 'awaiting_approval' || job.state === 'verifying',
    );
  }

  async start(key: string): Promise<void> {
    await this.run(key);
  }

  async startAll(): Promise<void> {
    for (const key of [...this.jobs.keys()]) {
      const job = this.jobs.get(key);
      if (!job) continue;
      if (job.state === 'queued' || job.state === 'paused' || job.state === 'failed') {
        await this.run(key);
      }
    }
  }

  pause(key: string): void {
    const job = this.jobs.get(key);
    if (!job) return;
    job.abort?.abort();
    job.state = 'paused';
    job.message = 'Paused. Nothing is lost — resume when you are ready.';
    this.emit();
  }

  async resume(key: string): Promise<void> {
    const job = this.jobs.get(key);
    if (!job) return;
    if (job.state === 'paused' || job.state === 'failed') await this.run(key);
  }

  async cancel(key: string): Promise<void> {
    const job = this.jobs.get(key);
    if (!job) return;
    job.abort?.abort();
    job.state = 'cancelled';
    job.message = 'Cancelled. The partial file was removed from the laptop.';
    if (job.uploadId) {
      try {
        await this.client.cancelUpload(job.uploadId);
      } catch {
        // The host may already be gone; the local state is what matters.
      }
    }
    this.emit();
  }

  remove(key: string): void {
    const job = this.jobs.get(key);
    if (job && job.state !== 'uploading' && job.state !== 'awaiting_approval') {
      this.jobs.delete(key);
      this.emit();
    }
  }

  clearFinished(): void {
    for (const [key, job] of [...this.jobs.entries()]) {
      if (job.state === 'done' || job.state === 'cancelled' || job.state === 'declined') {
        this.jobs.delete(key);
      }
    }
    this.emit();
  }

  // ---- internals ---------------------------------------------------------

  private async run(key: string): Promise<void> {
    const job = this.jobs.get(key);
    if (!job || job.running) return;
    job.running = true;
    job.abort = new AbortController();
    const signal = job.abort.signal;

    try {
      let view = await this.resolveUpload(job, signal);
      if (!view) return; // cancelled or declined while waiting

      if (view.status === 'completed') {
        job.state = 'done';
        job.transferredBytes = view.size_bytes;
        job.checksum = view.checksum;
        job.finalName = view.final_name ?? view.name;
        job.message = null;
        return;
      }
      if (view.status === 'pending_approval') {
        job.state = 'awaiting_approval';
        job.message = 'Waiting for the laptop to accept this file…';
        this.emit();
        view = await this.waitForApproval(job, view.id, signal);
        if (!view) return;
      }
      if (view.status === 'declined') {
        job.state = 'declined';
        job.message = 'The laptop refused this file.';
        return;
      }

      job.state = 'uploading';
      job.message = null;
      job.uploadId = view.id;
      job.chunksTotal = view.total_chunks;
      job.chunksDone = view.completed_chunks.length;
      job.transferredBytes = view.received_bytes;
      this.recordSample(job, job.transferredBytes);
      this.emit();

      // Always trust the host's view of what is missing.
      let pending = [...view.missing_chunks].sort((left, right) => left - right);

      for (const index of pending) {
        if (signal.aborted) break;
        const start = index * view.chunk_size;
        const end = Math.min(start + view.chunk_size, view.size_bytes);
        const blob = job.file.slice(start, end);
        const base = view.received_bytes;

        let attempt = 0;
        for (;;) {
          try {
            view = await this.client.putChunk(
              view.id,
              index,
              blob,
              (loaded) => {
                this.recordSample(job, base + Math.min(loaded, blob.size));
                job.transferredBytes = base + Math.min(loaded, blob.size);
                this.emit();
              },
              signal,
            );
            break;
          } catch (error) {
            if (signal.aborted) throw error;
            // Retrying cannot help when the host has already decided: the
            // session is gone (410) or this device is not approved (401).
            if (sessionEnded(error) || awaitingApproval(error)) throw error;
            attempt += 1;
            if (attempt > this.maxRetries) throw error;
            job.message = `Connection hiccup — retrying chunk ${index + 1}…`;
            this.emit();
            await this.sleep(600 * attempt);
          }
        }

        job.serverView = view;
        job.transferredBytes = view.received_bytes;
        job.chunksDone = view.completed_chunks.length;
        job.chunksTotal = view.total_chunks;
        this.recordSample(job, view.received_bytes);
        this.emit();
      }

      if (signal.aborted) {
        job.state = 'paused';
        job.message = 'Paused. Nothing is lost — resume when you are ready.';
        return;
      }

      job.state = 'verifying';
      job.message = 'The laptop is verifying the file (BLAKE3)…';
      this.emit();

      const done = await this.client.completeUpload(view.id);
      job.state = 'done';
      job.transferredBytes = done.size_bytes;
      job.checksum = done.checksum;
      job.finalName = done.final_name;
      job.message = null;
    } catch (error) {
      if (signal.aborted) {
        job.state = 'paused';
        job.message = 'Paused. Nothing is lost — resume when you are ready.';
      } else if (awaitingApproval(error)) {
        // The session may be fine; this device simply is not approved (host
        // restart, or the host revoked it). Keep the upload resumable.
        job.state = 'paused';
        job.message =
          'Waiting for the laptop to approve this device again — resume when it does.';
      } else if (sessionEnded(error)) {
        job.state = 'failed';
        job.message =
          'The laptop stopped sharing. Scan a new QR code, then send this file again to resume.';
      } else {
        job.state = 'failed';
        job.message = describeError(error);
      }
    } finally {
      job.running = false;
      job.abort = null;
      this.emit();
    }
  }

  /** Find (or create) the host-side upload for this job. */
  private async resolveUpload(job: Job, signal: AbortSignal): Promise<UploadView | null> {
    if (job.uploadId) {
      try {
        const view = await this.client.uploadStatus(job.uploadId);
        job.serverView = view;
        if (view.status === 'cancelled' || view.status === 'declined') {
          job.state = view.status === 'declined' ? 'declined' : 'cancelled';
          job.message = 'The laptop no longer has this upload.';
          return null;
        }
        return view;
      } catch {
        // The host forgot it (restart with a fresh database): start again.
        job.uploadId = null;
        job.serverView = null;
      }
    }
    if (signal.aborted) return null;

    const view = await this.client.createUpload({
      name: job.file.name,
      size_bytes: job.file.size,
      resume_key: job.resumeKey,
    });
    job.uploadId = view.id;
    job.serverView = view;
    job.chunksTotal = view.total_chunks;
    job.chunksDone = view.completed_chunks.length;
    job.transferredBytes = view.received_bytes;
    return view;
  }

  /** Poll the host until the file is accepted, declined, or we give up. */
  private async waitForApproval(
    job: Job,
    uploadId: string,
    signal: AbortSignal,
  ): Promise<UploadView | null> {
    for (;;) {
      if (signal.aborted) return null;
      await this.sleep(this.pollIntervalMs);
      if (signal.aborted) return null;
      const view = await this.client.uploadStatus(uploadId);
      job.serverView = view;
      if (view.status !== 'pending_approval') return view;
      this.emit();
    }
  }

  private recordSample(job: Job, bytes: number): void {
    const at = this.now();
    job.samples.push({ at, bytes });
    const cutoff = at - this.speedWindowMs;
    while (job.samples.length > 2 && job.samples[0] && job.samples[0].at < cutoff) {
      job.samples.shift();
    }
    if (job.samples.length > 64) job.samples.shift();
  }

  private speed(job: Job): number {
    const first = job.samples[0];
    const last = job.samples[job.samples.length - 1];
    if (!first || !last) return 0;
    const elapsed = (last.at - first.at) / 1000;
    if (elapsed <= 0) return 0;
    const delta = last.bytes - first.bytes;
    if (delta <= 0) return 0;
    return delta / elapsed;
  }

  private view(job: Job): JobView {
    const bytesPerSec = this.speed(job);
    const remaining = Math.max(0, job.file.size - job.transferredBytes);
    const etaSeconds =
      bytesPerSec > 0 && remaining > 0 ? remaining / bytesPerSec : job.state === 'done' ? 0 : null;
    return {
      key: job.key,
      uploadId: job.uploadId,
      name: job.file.name,
      sizeBytes: job.file.size,
      transferredBytes: job.transferredBytes,
      bytesPerSec,
      etaSeconds,
      state: job.state,
      message: job.message,
      checksum: job.checksum,
      finalName: job.finalName,
      chunksDone: job.chunksDone,
      chunksTotal: job.chunksTotal,
      actionable: job.state === 'paused' || job.state === 'failed' || job.state === 'queued',
    };
  }

  private emit(): void {
    this.onChange(this.snapshot());
  }
}

/** Stable key for one file choice (same file re-picked keeps its queue slot). */
export function jobKey(file: File): string {
  return `${file.name}|${file.size}|${file.lastModified}`;
}

function describeError(error: unknown): string {
  if (error instanceof Error) return error.message;
  return String(error);
}
