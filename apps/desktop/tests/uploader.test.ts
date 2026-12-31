import { describe, expect, it } from 'vitest';
import { ApiError } from '../src/lib/api';
import { UploadEngine, type JobView, type UploaderClient } from '../src/lib/uploader';
import type { CompleteResponse, UploadStatus, UploadView } from '../src/lib/types';

const CHUNK = 4;

/** In-memory stand-in for the host's upload API. */
class FakeHost implements UploaderClient {
  readonly chunkSize = CHUNK;
  sizeBytes = 0;
  name = '';
  status: UploadStatus = 'accepted';
  approvalPollsNeeded = 0;
  putIndices: number[] = [];
  chunkSizes: number[] = [];
  completed = new Set<number>();
  createCalls = 0;
  completeCalls = 0;
  failNextPuts = 0;
  cancelCalls = 0;
  /** Called before each chunk so tests can block or throw. */
  beforePut?: (index: number) => Promise<void>;

  async createUpload(input: { name: string; size_bytes: number }): Promise<UploadView> {
    this.createCalls += 1;
    this.name = input.name;
    this.sizeBytes = input.size_bytes;
    return this.view();
  }

  async uploadStatus(): Promise<UploadView> {
    if (this.approvalPollsNeeded > 0) {
      this.approvalPollsNeeded -= 1;
      if (this.approvalPollsNeeded === 0) this.status = 'accepted';
    }
    return this.view();
  }

  async putChunk(
    _uploadId: string,
    index: number,
    blob: Blob,
    onProgress?: (loaded: number) => void,
  ): Promise<UploadView> {
    if (this.beforePut) await this.beforePut(index);
    if (this.failNextPuts > 0) {
      this.failNextPuts -= 1;
      throw new Error('network hiccup');
    }
    this.putIndices.push(index);
    this.chunkSizes.push(blob.size);
    onProgress?.(blob.size);
    this.completed.add(index);
    this.status = 'in_progress';
    return this.view();
  }

  async completeUpload(): Promise<CompleteResponse> {
    this.completeCalls += 1;
    this.status = 'completed';
    const view = this.view();
    return {
      upload: view,
      checksum: 'f'.repeat(64),
      final_name: this.name,
      size_bytes: this.sizeBytes,
      duration_ms: 10,
      average_bytes_per_sec: 1000,
    };
  }

  async cancelUpload(): Promise<UploadView> {
    this.cancelCalls += 1;
    this.status = 'cancelled';
    return this.view();
  }

  totalChunks(): number {
    return Math.ceil(this.sizeBytes / this.chunkSize);
  }

  view(): UploadView {
    const total = this.totalChunks();
    const completed = [...this.completed].sort((left, right) => left - right);
    const missing = Array.from({ length: total }, (_, index) => index).filter(
      (index) => !this.completed.has(index),
    );
    return {
      id: 'up_test',
      name: this.name,
      size_bytes: this.sizeBytes,
      chunk_size: this.chunkSize,
      total_chunks: total,
      completed_chunks: completed,
      missing_chunks: missing,
      received_bytes: completed.reduce((sum, index) => {
        const start = index * this.chunkSize;
        return sum + Math.min(this.chunkSize, this.sizeBytes - start);
      }, 0),
      status: this.status,
      device_id: 'dev_1',
      device_name: 'test phone',
      checksum: null,
      final_name: null,
      error: null,
      created_at_ms: 0,
    };
  }
}

function makeEngine(host: FakeHost, updates: JobView[][]) {
  let clock = 0;
  return new UploadEngine({
    client: host,
    chunkSize: CHUNK,
    onChange: (jobs) => updates.push(jobs),
    sleep: async () => {
      clock += 1;
    },
    now: () => {
      clock += 1;
      return clock;
    },
    maxRetries: 1,
  });
}

async function waitFor(predicate: () => boolean, ticks = 50): Promise<void> {
  for (let index = 0; index < ticks; index += 1) {
    if (predicate()) return;
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
  throw new Error('condition not met in time');
}

function makeFile(bytes: number[]): File {
  return new File([new Uint8Array(bytes)], 'holiday.bin', { lastModified: 1_700_000_000 });
}

describe('UploadEngine', () => {
  it('finishes a zero-byte file without sending a chunk', async () => {
    const host = new FakeHost();
    const engine = makeEngine(host, []);

    engine.addFiles([new File([], 'empty.bin')]);
    await engine.startAll();

    const [job] = engine.snapshot();
    expect(host.putIndices).toEqual([]);
    expect(host.completeCalls).toBe(1);
    expect(job?.state).toBe('done');
    expect(job?.chunksTotal).toBe(0);
    expect(job?.chunksDone).toBe(0);
    expect(job?.transferredBytes).toBe(0);
    expect(engine.hasActiveJobs()).toBe(false);
  });

  it('stops making requests when the host reports the session ended', async () => {
    const host = new FakeHost();
    const engine = makeEngine(host, []);
    let putAttempts = 0;
    host.beforePut = async () => {
      putAttempts += 1;
      throw new ApiError(410, 'session_stopped', 'the host stopped sharing');
    };

    engine.addFiles([makeFile([0, 1, 2, 3, 4])]);
    await engine.startAll();

    const [job] = engine.snapshot();
    expect(putAttempts).toBe(1); // a terminal error is not retried
    expect(host.putIndices).toEqual([]);
    expect(host.completeCalls).toBe(0);
    expect(job?.state).toBe('failed');
    expect(job?.message).toMatch(/stopped sharing/i);
    expect(engine.hasActiveJobs()).toBe(false);
  });

  it('treats 401 as awaiting approval instead of an expired session', async () => {
    const host = new FakeHost();
    const engine = makeEngine(host, []);
    let putAttempts = 0;
    host.beforePut = async () => {
      putAttempts += 1;
      throw new ApiError(401, 'not_paired', 'This device is not approved.');
    };

    engine.addFiles([makeFile([0, 1, 2, 3, 4])]);
    await engine.startAll();

    const [job] = engine.snapshot();
    expect(putAttempts).toBe(1);
    expect(job?.state).toBe('paused'); // resumable: approval may come back
    expect(job?.message).toMatch(/approve/i);
    expect(job?.state).not.toBe('failed');
    expect(engine.hasActiveJobs()).toBe(false);
  });

  it('sends every chunk in order and finalizes', async () => {
    const host = new FakeHost();
    const updates: JobView[][] = [];
    const engine = makeEngine(host, updates);
    const file = makeFile([0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);

    engine.addFiles([file]);
    const [queued] = engine.snapshot();
    expect(queued?.state).toBe('queued');

    await engine.startAll();
    const [job] = engine.snapshot();
    expect(job?.state).toBe('done');
    expect(job?.checksum).toBe('f'.repeat(64));
    expect(host.putIndices).toEqual([0, 1, 2]);
    expect(host.chunkSizes).toEqual([4, 4, 2]);
    expect(host.completeCalls).toBe(1);
    expect(job?.transferredBytes).toBe(10);
    expect(job?.chunksDone).toBe(3);
  });

  it('only sends the chunks the host is missing', async () => {
    const host = new FakeHost();
    host.completed = new Set([0, 2]);
    host.sizeBytes = 10;
    const updates: JobView[][] = [];
    const engine = makeEngine(host, updates);

    engine.addFiles([makeFile([0, 1, 2, 3, 4, 5, 6, 7, 8, 9])]);
    await engine.startAll();

    expect(host.putIndices).toEqual([1]);
    expect(engine.snapshot()[0]?.state).toBe('done');
  });

  it('waits for host approval before sending data', async () => {
    const host = new FakeHost();
    host.approvalPollsNeeded = 2;
    host.status = 'pending_approval';
    host.sizeBytes = 8;
    const updates: JobView[][] = [];
    const engine = makeEngine(host, updates);

    engine.addFiles([makeFile([0, 1, 2, 3, 4, 5, 6, 7])]);
    await engine.startAll();

    const states = updates.map((jobs) => jobs[0]?.state);
    expect(states).toContain('awaiting_approval');
    expect(engine.snapshot()[0]?.state).toBe('done');
    expect(host.putIndices).toEqual([0, 1]);
  });

  it('stops when the host declines the file', async () => {
    const host = new FakeHost();
    host.status = 'declined';
    host.sizeBytes = 4;
    const updates: JobView[][] = [];
    const engine = makeEngine(host, updates);

    engine.addFiles([makeFile([0, 1, 2, 3])]);
    await engine.startAll();

    expect(engine.snapshot()[0]?.state).toBe('declined');
    expect(host.putIndices).toEqual([]);
    expect(host.completeCalls).toBe(0);
  });

  it('retries a chunk once before giving up', async () => {
    const host = new FakeHost();
    host.sizeBytes = 4;
    host.failNextPuts = 1;
    const updates: JobView[][] = [];
    const engine = makeEngine(host, updates);

    engine.addFiles([makeFile([0, 1, 2, 3])]);
    await engine.startAll();

    expect(engine.snapshot()[0]?.state).toBe('done');
    expect(host.putIndices).toEqual([0]);
  });

  it('marks the job failed when retries run out', async () => {
    const host = new FakeHost();
    host.sizeBytes = 4;
    host.failNextPuts = 5;
    const updates: JobView[][] = [];
    const engine = makeEngine(host, updates);

    engine.addFiles([makeFile([0, 1, 2, 3])]);
    await engine.startAll();

    const job = engine.snapshot()[0];
    expect(job?.state).toBe('failed');
    expect(job?.message).toMatch(/network hiccup/);
  });

  it('pauses and resumes without re-sending finished chunks', async () => {
    const host = new FakeHost();
    host.sizeBytes = 12;
    const updates: JobView[][] = [];
    const engine = makeEngine(host, updates);

    const gate: { release: (() => void) | null } = { release: null };
    let blocked: Promise<void> | null = null;
    host.beforePut = async (index) => {
      if (index !== 1 || blocked) return;
      blocked = new Promise<void>((resolve) => {
        gate.release = resolve;
      });
      await blocked;
    };

    engine.addFiles([makeFile([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11])]);
    const running = engine.startAll();

    // Wait until chunk 0 landed and chunk 1 is blocked in flight.
    await waitFor(() => host.putIndices.length === 1 && blocked !== null);
    engine.pause(engine.snapshot()[0]!.key);
    expect(engine.snapshot()[0]?.state).toBe('paused');

    gate.release?.();
    await running;
    expect(engine.snapshot()[0]?.state).toBe('paused');

    host.beforePut = undefined;
    await engine.resume(engine.snapshot()[0]!.key);

    expect(engine.snapshot()[0]?.state).toBe('done');
    // Each chunk index was sent exactly once, in order.
    expect(host.putIndices).toEqual([...new Set(host.putIndices)]);
    expect(host.putIndices.length).toBe(3);
  });

  it('cancels the host-side upload', async () => {
    const host = new FakeHost();
    host.sizeBytes = 4;
    const updates: JobView[][] = [];
    const engine = makeEngine(host, updates);

    engine.addFiles([makeFile([0, 1, 2, 3])]);
    await engine.startAll();
    await engine.cancel(engine.snapshot()[0]!.key);

    expect(engine.snapshot()[0]?.state).toBe('cancelled');
  });

  it('does not queue the same file twice', () => {
    const host = new FakeHost();
    const updates: JobView[][] = [];
    const engine = makeEngine(host, updates);
    const file = makeFile([1, 2, 3]);
    engine.addFiles([file]);
    engine.addFiles([file]);
    expect(engine.snapshot()).toHaveLength(1);
  });
});
