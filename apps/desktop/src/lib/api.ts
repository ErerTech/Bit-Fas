// Phone-client HTTP binding.
//
// The client only talks to the host that served the page. There is no base URL
// configuration, no CDN and no analytics: every request is same-origin.

import type {
  CompleteResponse,
  CreateUploadInput,
  FileList,
  PairInput,
  PairResponse,
  SessionDescription,
  SharedFile,
  UploadList,
  UploadView,
} from './types';

/** Error thrown for any non-2xx response, carrying the host's error code. */
export class ApiError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
    this.code = code;
  }
}

/**
 * Map the host's terminal error codes to the states the UI must show.
 *
 * `session_stopped` (HTTP 410) means the sharing session itself is over: every
 * token is dead and the phone has to scan a new QR code.
 *
 * `not_paired` (HTTP 401) only means *this device* is not approved — the
 * session can be running perfectly well, so the user must be told to wait for
 * approval, not that the session expired.
 *
 * Everything else (pairing errors, permission errors, network failures) is a
 * different situation and must not be mistaken for either of the above.
 */
export function sessionEnded(error: unknown): boolean {
  return error instanceof ApiError && (error.status === 410 || error.code === 'session_stopped');
}

/** True when this device is unapproved but the session may still be running. */
export function awaitingApproval(error: unknown): boolean {
  return error instanceof ApiError && (error.status === 401 || error.code === 'not_paired');
}

export interface ClientOptions {
  /** Origin prefix; empty means "the page's own origin". */
  baseUrl?: string;
  fetchImpl?: typeof fetch;
}

const REQUEST_HEADER = 'x-bitfast-request';

export class BitFastClient {
  private readonly baseUrl: string;
  private readonly fetchImpl: typeof fetch;

  constructor(options: ClientOptions = {}) {
    this.baseUrl = options.baseUrl ?? '';
    this.fetchImpl = options.fetchImpl ?? fetch.bind(globalThis);
  }

  // ---- pairing -----------------------------------------------------------

  async pair(input: PairInput): Promise<PairResponse> {
    return this.request<PairResponse>('POST', '/api/v1/pair', { body: input });
  }

  async pairStatus(requestId: string): Promise<PairResponse> {
    return this.request<PairResponse>(
      'GET',
      `/api/v1/pair/${encodeURIComponent(requestId)}`,
    );
  }

  async unpair(): Promise<void> {
    await this.request<unknown>('POST', '/api/v1/unpair', { body: {} });
  }

  // ---- session -----------------------------------------------------------

  async session(): Promise<SessionDescription> {
    return this.request<SessionDescription>('GET', '/api/v1/session');
  }

  async files(): Promise<SharedFile[]> {
    const list = await this.request<FileList>('GET', '/api/v1/files');
    return list.files;
  }

  /** Direct download URL; the browser handles the transfer and its own resume. */
  downloadUrl(fileId: string): string {
    return `${this.baseUrl}/api/v1/files/${encodeURIComponent(fileId)}`;
  }

  // ---- uploads -----------------------------------------------------------

  async uploads(): Promise<UploadView[]> {
    const list = await this.request<UploadList>('GET', '/api/v1/uploads');
    return list.uploads;
  }

  async createUpload(input: CreateUploadInput): Promise<UploadView> {
    return this.request<UploadView>('POST', '/api/v1/uploads', { body: input });
  }

  async uploadStatus(uploadId: string): Promise<UploadView> {
    return this.request<UploadView>(
      'GET',
      `/api/v1/uploads/${encodeURIComponent(uploadId)}`,
    );
  }

  async completeUpload(uploadId: string): Promise<CompleteResponse> {
    return this.request<CompleteResponse>(
      'POST',
      `/api/v1/uploads/${encodeURIComponent(uploadId)}/complete`,
      { body: {} },
    );
  }

  async cancelUpload(uploadId: string): Promise<UploadView> {
    return this.request<UploadView>(
      'POST',
      `/api/v1/uploads/${encodeURIComponent(uploadId)}/cancel`,
      { body: {} },
    );
  }

  /**
   * Send one chunk as a raw body.
   *
   * Uses XHR when available so the UI gets real upload progress. Only the
   * current chunk (<= 8 MiB by default) is ever held in browser memory.
   */
  async putChunk(
    uploadId: string,
    index: number,
    blob: Blob,
    onProgress?: (loaded: number) => void,
    signal?: AbortSignal,
  ): Promise<UploadView> {
    const url = `${this.baseUrl}/api/v1/uploads/${encodeURIComponent(uploadId)}/chunks/${index}`;

    if (typeof XMLHttpRequest === 'undefined') {
      const response = await this.fetchImpl(url, {
        method: 'PUT',
        body: blob,
        headers: { [REQUEST_HEADER]: '1' },
        credentials: 'same-origin',
        signal,
      });
      if (!response.ok) throw await toApiError(response);
      if (onProgress) onProgress(blob.size);
      return (await response.json()) as UploadView;
    }

    return new Promise<UploadView>((resolve, reject) => {
      const xhr = new XMLHttpRequest();
      xhr.open('PUT', url, true);
      xhr.withCredentials = true;
      xhr.setRequestHeader(REQUEST_HEADER, '1');
      xhr.setRequestHeader('accept', 'application/json');
      if (xhr.upload && onProgress) {
        xhr.upload.onprogress = (event) => {
          if (event.lengthComputable) onProgress(event.loaded);
        };
      }
      xhr.onload = () => {
        if (xhr.status >= 200 && xhr.status < 300) {
          try {
            resolve(JSON.parse(xhr.responseText) as UploadView);
          } catch (error) {
            reject(new ApiError(xhr.status, 'bad_response', `Unreadable host response: ${String(error)}`));
          }
          return;
        }
        reject(parseXhrError(xhr));
      };
      xhr.onerror = () =>
        reject(new ApiError(0, 'network_error', 'The connection to the laptop was lost.'));
      xhr.onabort = () => reject(new ApiError(0, 'aborted', 'Transfer paused.'));
      xhr.ontimeout = () =>
        reject(new ApiError(0, 'timeout', 'The laptop did not answer in time.'));

      if (signal) {
        if (signal.aborted) {
          reject(new ApiError(0, 'aborted', 'Transfer paused.'));
          return;
        }
        signal.addEventListener('abort', () => xhr.abort(), { once: true });
      }

      xhr.send(blob);
    });
  }

  // ---- internals ---------------------------------------------------------

  private async request<T>(
    method: string,
    path: string,
    options: { body?: unknown; signal?: AbortSignal } = {},
  ): Promise<T> {
    const headers: Record<string, string> = { accept: 'application/json' };
    if (method !== 'GET' && method !== 'HEAD') headers[REQUEST_HEADER] = '1';

    let body: BodyInit | undefined;
    if (options.body !== undefined) {
      headers['content-type'] = 'application/json';
      body = JSON.stringify(options.body);
    }

    let response: Response;
    try {
      response = await this.fetchImpl(`${this.baseUrl}${path}`, {
        method,
        headers,
        body,
        credentials: 'same-origin',
        signal: options.signal,
      });
    } catch (error) {
      if (error instanceof DOMException && error.name === 'AbortError') {
        throw new ApiError(0, 'aborted', 'Request cancelled.');
      }
      throw new ApiError(
        0,
        'network_error',
        'Cannot reach the laptop. Check that the Bit-Fast session is still running and that you are on the same Wi-Fi.',
      );
    }

    if (!response.ok) throw await toApiError(response);
    if (response.status === 204) return undefined as T;
    const text = await response.text();
    if (!text) return undefined as T;
    return JSON.parse(text) as T;
  }
}

async function toApiError(response: Response): Promise<ApiError> {
  let code = `http_${response.status}`;
  let message = `The laptop answered with status ${response.status}.`;
  try {
    const body = (await response.json()) as { error?: { code?: string; message?: string } };
    if (body.error?.code) code = body.error.code;
    if (body.error?.message) message = body.error.message;
  } catch {
    // Keep the generic message.
  }
  return new ApiError(response.status, code, message);
}

function parseXhrError(xhr: XMLHttpRequest): ApiError {
  let code = `http_${xhr.status}`;
  let message = `The laptop answered with status ${xhr.status}.`;
  try {
    const body = JSON.parse(xhr.responseText) as { error?: { code?: string; message?: string } };
    if (body.error?.code) code = body.error.code;
    if (body.error?.message) message = body.error.message;
  } catch {
    // Keep the generic message.
  }
  return new ApiError(xhr.status, code, message);
}
