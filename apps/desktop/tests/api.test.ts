import { describe, expect, it } from 'vitest';
import { ApiError, BitFastClient, awaitingApproval, sessionEnded } from '../src/lib/api';
import type { UploadView } from '../src/lib/types';

interface FetchCall {
  url: string;
  init: RequestInit;
}

/** Minimal fetch double that records calls. */
function fakeFetch(handler: (url: string, init: RequestInit) => Promise<Response>) {
  const calls: FetchCall[] = [];
  const impl = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = typeof input === 'string' ? input : input.toString();
    const requestInit = init ?? {};
    calls.push({ url, init: requestInit });
    return handler(url, requestInit);
  }) as unknown as typeof fetch;
  return { impl, calls };
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'content-type': 'application/json' },
  });
}

const UPLOAD_VIEW: UploadView = {
  id: 'up_1',
  name: 'a.bin',
  size_bytes: 3,
  chunk_size: 3,
  total_chunks: 1,
  completed_chunks: [0],
  missing_chunks: [],
  received_bytes: 3,
  status: 'in_progress',
  device_id: 'dev_1',
  device_name: 'phone',
  checksum: null,
  final_name: null,
  error: null,
  created_at_ms: 0,
};

describe('BitFastClient', () => {
  it('sends the request header only on state-changing calls', async () => {
    const { impl, calls } = fakeFetch(async () => jsonResponse({ files: [] }));
    const client = new BitFastClient({ fetchImpl: impl });

    await client.files();
    const firstHeaders = calls[0]?.init.headers as Record<string, string>;
    expect(firstHeaders['x-bitfast-request']).toBeUndefined();
    expect(calls[0]?.init.credentials).toBe('same-origin');

    await client.pair({ code: 'ABC', device_key: 'key-1234', device_name: 'x', platform: 'ios' });
    const secondHeaders = calls[1]?.init.headers as Record<string, string>;
    expect(secondHeaders['x-bitfast-request']).toBe('1');
    expect(calls[1]?.init.method).toBe('POST');
    expect(JSON.parse(String(calls[1]?.init.body))).toMatchObject({ code: 'ABC' });
  });

  it('turns error responses into ApiError with the host code', async () => {
    const { impl } = fakeFetch(async () =>
      jsonResponse({ error: { code: 'session_stopped', message: 'host stopped' } }, 410),
    );
    const client = new BitFastClient({ fetchImpl: impl });

    await expect(client.session()).rejects.toMatchObject({
      name: 'ApiError',
      status: 410,
      code: 'session_stopped',
      message: 'host stopped',
    });
  });

  it('reports an unreachable host with a helpful message', async () => {
    const { impl } = fakeFetch(async () => {
      throw new TypeError('Failed to fetch');
    });
    const client = new BitFastClient({ fetchImpl: impl });

    const error = await client.session().catch((err: unknown) => err);
    expect(error).toBeInstanceOf(ApiError);
    expect((error as ApiError).code).toBe('network_error');
    expect((error as ApiError).message).toMatch(/same Wi-Fi/);
  });

  it('falls back to a generic code when the body is not JSON', async () => {
    const { impl } = fakeFetch(async () => new Response('<html>nope</html>', { status: 500 }));
    const client = new BitFastClient({ fetchImpl: impl });
    const error = await client.files().catch((err: unknown) => err);
    expect((error as ApiError).code).toBe('http_500');
  });

  it('maps the host error codes to session states without conflating them', () => {
    // 410 / session_stopped: the sharing session is over.
    expect(sessionEnded(new ApiError(410, 'session_stopped', 'gone'))).toBe(true);
    expect(awaitingApproval(new ApiError(410, 'session_stopped', 'gone'))).toBe(false);

    // 401 / not_paired: only this device lacks approval; the session may be fine.
    expect(awaitingApproval(new ApiError(401, 'not_paired', 'not approved'))).toBe(true);
    expect(sessionEnded(new ApiError(401, 'not_paired', 'not approved'))).toBe(false);

    // Pairing and permission errors are neither.
    for (const error of [
      new ApiError(403, 'pairing_expired', 'expired'),
      new ApiError(403, 'pairing_invalid', 'invalid'),
      new ApiError(403, 'upload_not_allowed', 'denied'),
      new ApiError(404, 'unknown_upload', 'gone'),
      new ApiError(500, 'internal', 'boom'),
      new ApiError(0, 'network_error', 'offline'),
      new Error('boom'),
      'nope',
    ]) {
      expect(sessionEnded(error)).toBe(false);
      expect(awaitingApproval(error)).toBe(false);
    }
  });

  it('builds encoded download urls', () => {
    const client = new BitFastClient();
    expect(client.downloadUrl('file_ab12')).toBe('/api/v1/files/file_ab12');
    expect(client.downloadUrl('a b/c')).toBe('/api/v1/files/a%20b%2Fc');
  });

  it('sends chunks through fetch when XMLHttpRequest is unavailable', async () => {
    const { impl, calls } = fakeFetch(async () => jsonResponse(UPLOAD_VIEW));
    const client = new BitFastClient({ fetchImpl: impl });
    const progress: number[] = [];
    const view = await client.putChunk(
      'up_1',
      0,
      new Blob([new Uint8Array([1, 2, 3])]),
      (loaded) => progress.push(loaded),
    );
    expect(view.completed_chunks).toEqual([0]);
    expect(progress).toEqual([3]);
    expect(calls[0]?.init.method).toBe('PUT');
    expect(calls[0]?.url).toBe('/api/v1/uploads/up_1/chunks/0');
    const headers = calls[0]?.init.headers as Record<string, string>;
    expect(headers['x-bitfast-request']).toBe('1');
  });
});
