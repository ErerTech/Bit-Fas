#!/usr/bin/env node
/**
 * Bit-Fast *UI development harness* — NOT the product.
 *
 * It serves the built phone client and answers the same HTTP contract as
 * `bitfast-server`, but keeps everything in memory: chunks are counted, not
 * stored, and the checksum is fabricated. Use it to work on the interface
 * without a Rust toolchain:
 *
 *   npm run build:mobile   # in apps/desktop
 *   node tools/dev-harness/server.mjs --port 4173
 *
 * The real transfers are implemented in Rust; this file deliberately cannot
 * move a file and says so on every page it serves.
 */

import { createServer } from 'node:http';
import { createReadStream, existsSync, statSync } from 'node:fs';
import { randomBytes } from 'node:crypto';
import { extname, join, normalize, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = fileURLToPath(new URL('.', import.meta.url));
const repoRoot = resolve(here, '../..');
const webRoot = join(repoRoot, 'crates/bitfast-server/mobile-web');

const args = process.argv.slice(2);
const portArg = args.indexOf('--port');
const PORT = portArg >= 0 ? Number(args[portArg + 1]) : 4173;
const HOST = '0.0.0.0';
const CHUNK_SIZE = 8 * 1024 * 1024;
const APPROVAL_DELAY_MS = 3000;

const MIME = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
};

/** In-memory session state. */
const state = {
  sessionId: 'session_dev',
  hostName: 'Bit-Fast (mock host)',
  device: null,
  uploads: new Map(),
  chunks: new Map(),
};

const sharedFiles = [
  { id: 'file_demo_001', name: 'holiday-photo.jpg', size_bytes: 4_512_000, mime: 'image/jpeg' },
  { id: 'file_demo_002', name: 'packing-list.pdf', size_bytes: 182_400, mime: 'application/pdf' },
  { id: 'file_demo_003', name: 'video-clip.mp4', size_bytes: 734_003_200, mime: 'video/mp4' },
];

function json(response, status, body) {
  const payload = JSON.stringify(body);
  response.writeHead(status, {
    'content-type': 'application/json',
    'content-length': Buffer.byteLength(payload),
    'cache-control': 'no-store',
  });
  response.end(payload);
}

function error(response, status, code, message) {
  json(response, status, { error: { code, message } });
}

function readBody(request) {
  return new Promise((resolveBody, reject) => {
    const chunks = [];
    request.on('data', (chunk) => chunks.push(chunk));
    request.on('end', () => resolveBody(Buffer.concat(chunks)));
    request.on('error', reject);
  });
}

function cookieToken(request) {
  const header = request.headers.cookie ?? '';
  for (const part of header.split(';')) {
    const [key, value] = part.trim().split('=');
    if (key === 'bitfast_device' && value) return value;
  }
  return null;
}

function authed(request) {
  return state.device && cookieToken(request) === state.device.token;
}

function view(upload) {
  const completed = [...(state.chunks.get(upload.id) ?? new Set())].sort((a, b) => a - b);
  const total = upload.total_chunks;
  const missing = Array.from({ length: total }, (_, index) => index).filter(
    (index) => !completed.includes(index),
  );
  const received = completed.reduce(
    (sum, index) =>
      sum + Math.min(upload.chunk_size, upload.size_bytes - index * upload.chunk_size),
    0,
  );
  return {
    id: upload.id,
    name: upload.name,
    size_bytes: upload.size_bytes,
    chunk_size: upload.chunk_size,
    total_chunks: total,
    completed_chunks: completed,
    missing_chunks: missing,
    received_bytes: received,
    status: upload.status,
    device_id: state.device?.id ?? 'dev_mock',
    device_name: state.device?.name ?? 'phone',
    checksum: upload.checksum ?? null,
    final_name: upload.final_name ?? null,
    error: upload.error ?? null,
    created_at_ms: upload.created_at_ms,
  };
}

function serveStatic(request, response, pathname) {
  const relative = pathname === '/' ? '/index.html' : pathname;
  const target = normalize(join(webRoot, relative));
  if (!target.startsWith(webRoot) || !existsSync(target) || !statSync(target).isFile()) {
    response.writeHead(404, { 'content-type': 'text/plain' });
    response.end('Not found. Run `npm run build:mobile` in apps/desktop first.');
    return;
  }
  response.writeHead(200, {
    'content-type': MIME[extname(target)] ?? 'application/octet-stream',
    'cache-control': 'no-store',
  });
  createReadStream(target).pipe(response);
}

const server = createServer(async (request, response) => {
  const url = new URL(request.url ?? '/', `http://${request.headers.host ?? 'localhost'}`);
  const pathname = url.pathname;
  const method = request.method ?? 'GET';

  // The mock never pretends to be the real thing.
  if (pathname === '/mock-notice') {
    json(response, 200, {
      mock: true,
      warning:
        'Development harness: transfers and checksums are simulated. Run the Rust server for real transfers.',
    });
    return;
  }

  if (pathname === '/api/v1/pair' && method === 'POST') {
    const body = JSON.parse((await readBody(request)).toString() || '{}');
    if (!body.code || String(body.code).length < 6) {
      error(response, 403, 'pairing_invalid', 'That pairing code is not valid (mock).');
      return;
    }
    const device = {
      id: `dev_${randomBytes(4).toString('hex')}`,
      token: randomBytes(16).toString('hex'),
      name: body.device_name || 'Phone',
      requestId: `req_${randomBytes(4).toString('hex')}`,
      approved: false,
    };
    state.device = device;
    setTimeout(() => {
      device.approved = true;
      console.log(`[mock] auto-approved ${device.name}`);
    }, APPROVAL_DELAY_MS);
    json(response, 202, {
      protocol: 1,
      request_id: device.requestId,
      device_id: device.id,
      state: 'pending',
      approved: false,
      host_name: state.hostName,
      auto_accept_uploads: true,
      server_time_ms: Date.now(),
    });
    return;
  }

  if (pathname.startsWith('/api/v1/pair/') && method === 'GET') {
    if (!state.device) {
      error(response, 403, 'pairing_invalid', 'No pairing request in flight (mock).');
      return;
    }
    const approved = state.device.approved;
    const headers = { 'cache-control': 'no-store' };
    if (approved) {
      headers['set-cookie'] = `bitfast_device=${state.device.token}; Path=/; HttpOnly; SameSite=Strict; Max-Age=43200`;
    }
    const payload = JSON.stringify({
      protocol: 1,
      request_id: state.device.requestId,
      device_id: state.device.id,
      state: approved ? 'approved' : 'pending',
      approved,
      host_name: state.hostName,
      auto_accept_uploads: true,
      server_time_ms: Date.now(),
    });
    response.writeHead(200, { ...headers, 'content-type': 'application/json' });
    response.end(payload);
    return;
  }

  if (pathname === '/api/v1/session' && method === 'GET') {
    if (!authed(request)) {
      error(response, 401, 'not_paired', 'This device is not approved (mock).');
      return;
    }
    json(response, 200, {
      protocol: 1,
      app_version: '0.1.0-mock',
      host_name: state.hostName,
      session_id: state.sessionId,
      device: { name: state.device.name, can_upload: true, can_download: true },
      transport: {
        mode: 'http',
        encrypted: false,
        warning:
          'Mock harness. The real app serves plain HTTP on your local network; traffic is not encrypted.',
      },
      chunk_size: CHUNK_SIZE,
      max_upload_bytes: 512 * 1024 * 1024 * 1024,
      auto_accept_uploads: true,
      server_time_ms: Date.now(),
    });
    return;
  }

  if (pathname === '/api/v1/files' && method === 'GET') {
    if (!authed(request)) return error(response, 401, 'not_paired', 'Not approved (mock).');
    json(response, 200, { files: sharedFiles });
    return;
  }

  if (pathname.startsWith('/api/v1/files/') && (method === 'GET' || method === 'HEAD')) {
    if (!authed(request)) return error(response, 401, 'not_paired', 'Not approved (mock).');
    const file = sharedFiles.find((entry) => pathname.endsWith(entry.id));
    if (!file) return error(response, 404, 'unknown_file', 'Unknown file (mock).');
    response.writeHead(200, {
      'content-type': file.mime,
      'content-length': file.size_bytes,
      'accept-ranges': 'bytes',
      'content-disposition': `attachment; filename="${file.name}"`,
      'cache-control': 'no-store',
    });
    response.end(
      method === 'HEAD'
        ? undefined
        : Buffer.from('Mock harness: the real Bit-Fast server streams the actual file here.'),
    );
    return;
  }

  if (pathname === '/api/v1/uploads' && method === 'GET') {
    if (!authed(request)) return error(response, 401, 'not_paired', 'Not approved (mock).');
    json(response, 200, { uploads: [...state.uploads.values()].map(view) });
    return;
  }

  if (pathname === '/api/v1/uploads' && method === 'POST') {
    if (!authed(request)) return error(response, 401, 'not_paired', 'Not approved (mock).');
    const body = JSON.parse((await readBody(request)).toString() || '{}');
    const key = `${body.name}|${body.size_bytes}|${body.resume_key ?? ''}`;
    const existing = [...state.uploads.values()].find((upload) => upload.key === key);
    if (existing) {
      json(response, 200, view(existing));
      return;
    }
    const upload = {
      id: `up_${randomBytes(4).toString('hex')}`,
      key,
      name: body.name ?? 'unnamed',
      size_bytes: Number(body.size_bytes ?? 0),
      chunk_size: CHUNK_SIZE,
      total_chunks: Math.max(1, Math.ceil(Number(body.size_bytes ?? 0) / CHUNK_SIZE)),
      status: 'accepted',
      created_at_ms: Date.now(),
    };
    state.uploads.set(upload.id, upload);
    state.chunks.set(upload.id, new Set());
    console.log(`[mock] upload announced: ${upload.name} (${upload.size_bytes} bytes)`);
    json(response, 200, view(upload));
    return;
  }

  const chunkMatch = /^\/api\/v1\/uploads\/([^/]+)\/chunks\/(\d+)$/.exec(pathname);
  if (chunkMatch && method === 'PUT') {
    if (!authed(request)) return error(response, 401, 'not_paired', 'Not approved (mock).');
    const upload = state.uploads.get(chunkMatch[1]);
    if (!upload) return error(response, 404, 'unknown_upload', 'Unknown upload (mock).');
    const index = Number(chunkMatch[2]);
    const body = await readBody(request);
    if (body.length > upload.chunk_size) {
      return error(response, 413, 'payload_too_large', 'Chunk too large (mock).');
    }
    state.chunks.get(upload.id).add(index);
    upload.status = 'in_progress';
    json(response, 200, view(upload));
    return;
  }

  const completeMatch = /^\/api\/v1\/uploads\/([^/]+)\/complete$/.exec(pathname);
  if (completeMatch && method === 'POST') {
    if (!authed(request)) return error(response, 401, 'not_paired', 'Not approved (mock).');
    const upload = state.uploads.get(completeMatch[1]);
    if (!upload) return error(response, 404, 'unknown_upload', 'Unknown upload (mock).');
    const completed = state.chunks.get(upload.id);
    if (completed.size < upload.total_chunks) {
      return error(
        response,
        409,
        'chunks_missing',
        `${upload.total_chunks - completed.size} chunk(s) missing (mock).`,
      );
    }
    upload.status = 'completed';
    upload.checksum = randomBytes(32).toString('hex');
    upload.final_name = upload.name;
    upload.duration_ms = 0;
    json(response, 200, {
      upload: view(upload),
      checksum: upload.checksum,
      final_name: upload.name,
      size_bytes: upload.size_bytes,
      duration_ms: 1000,
      average_bytes_per_sec: upload.size_bytes,
    });
    return;
  }

  const cancelMatch = /^\/api\/v1\/uploads\/([^/]+)\/cancel$/.exec(pathname);
  if (cancelMatch && method === 'POST') {
    if (!authed(request)) return error(response, 401, 'not_paired', 'Not approved (mock).');
    const upload = state.uploads.get(cancelMatch[1]);
    if (!upload) return error(response, 404, 'unknown_upload', 'Unknown upload (mock).');
    upload.status = 'cancelled';
    json(response, 200, view(upload));
    return;
  }

  const uploadMatch = /^\/api\/v1\/uploads\/([^/]+)$/.exec(pathname);
  if (uploadMatch && method === 'GET') {
    if (!authed(request)) return error(response, 401, 'not_paired', 'Not approved (mock).');
    const upload = state.uploads.get(uploadMatch[1]);
    if (!upload) return error(response, 404, 'unknown_upload', 'Unknown upload (mock).');
    json(response, 200, view(upload));
    return;
  }

  if (pathname === '/api/v1/unpair' && method === 'POST') {
    state.device = null;
    response.writeHead(200, {
      'content-type': 'application/json',
      'set-cookie': 'bitfast_device=; Path=/; Max-Age=0',
    });
    response.end('{"ok":true}');
    return;
  }

  if (pathname === '/health') {
    json(response, 200, { ok: true, app: 'bit-fast-mock', version: '0.1.0', protocol: 1 });
    return;
  }

  if (pathname.startsWith('/api/')) {
    error(response, 404, 'not_found', `No route for ${pathname} (mock).`);
    return;
  }

  serveStatic(request, response, pathname);
});

server.listen(PORT, HOST, () => {
  console.log(`Bit-Fast UI harness (mock backend) on http://${HOST}:${PORT}`);
  console.log(`Serving the built phone client from ${webRoot}`);
  console.log('Transfers are simulated. Pairing auto-approves after 3 seconds.');
});
