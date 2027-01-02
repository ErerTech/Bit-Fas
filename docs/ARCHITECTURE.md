# Architecture

## Layers

```
┌──────────────────────────────┐        ┌──────────────────────────────┐
│ apps/desktop (Tauri window)  │        │ phone browser (mobile client)│
│ React + TS                   │        │ React + TS, served by the    │
│  src/            host UI     │        │ server, same origin          │
│  src-tauri/      commands    │        │  mobile/                     │
└──────────────┬───────────────┘        └───────────────┬──────────────┘
               │ Tauri IPC (JSON: ids,            HTTP  │ same-origin fetch
               │ paths, settings, progress)             │ + cookies
               ▼                                        ▼
      ┌────────────────────────────────────────────────────────┐
      │ crates/bitfast-server — axum router, auth, QR, assets  │
      │  routes/{client,health,session,pair,files,uploads}     │
      └───────────────────────┬────────────────────────────────┘
                              ▼
      ┌────────────────────────────────────────────────────────┐
      │ crates/bitfast-core — protocol logic, no HTTP types    │
      │  session  shared  uploads  chunks  db  checksum        │
      │  sanitize  range  progress  tokens  fsutil  events     │
      └────────────────────────────────────────────────────────┘
```

The native mobile client adds a fourth piece:

```
┌────────────────────────────────────────┐
│ apps/mobile — Flutter (Dart)           │
│  screens, ClientController, dart:ffi   │
└───────────────┬────────────────────────┘
                │ paths, file descriptors, transfer ids,
                │ progress structs — never file bytes
                ▼
┌────────────────────────────────────────┐
│ crates/bitfast-ffi                     │
│  client.rs  safe Rust API + transfers  │
│  http.rs    HTTP/1.1 over pinned TLS   │
│  capi.rs    extern "C" surface         │
└───────────────┬────────────────────────┘
                │ bitfast_core::tls (pin) + tokio-rustls
                ▼
      host: bitfast-server over TLS 1.3
```

`bitfast-core` never imports `axum`, and `bitfast-server` never contains
transfer logic. That split is what lets the core suite run its tests without a
socket.

## Transports

The same router is served over one of two listeners, chosen when the session
starts (`ServerConfig::transport`):

| Mode | Listener | QR payload | Encryption |
| --- | --- | --- | --- |
| `Browser` | `axum::serve` on a tokio `TcpListener` | `http://ip:port/#p=CODE` | none (documented as such everywhere) |
| `Native` | `axum-server` + `tokio-rustls`, TLS 1.3 only | `bitfast://pair?ip=…&port=…&code=…&fp=…` | pinned self-signed certificate |

Minting happens per session (`bitfast-server/src/tls.rs`): `rcgen` creates a
certificate for the host name and LAN address, the fingerprint goes into
`SessionInfo` and into the QR code, and rustls is configured with
`with_protocol_versions(&[TLS13])` plus the ring provider. The client half
(`bitfast-core/src/tls.rs`) is a `ServerCertVerifier` that accepts exactly one
fingerprint, so no certificate authority, hostname check or expiry window is
involved. Both modes share pairing, approval, permissions, CSRF and rate limits;
only the wire changes.

The two modes never share a listener. A browser cannot verify a self-signed
certificate without an interstitial the project refuses to normalise, so an
encrypted session is for the app, and the UI says exactly that.

## The one rule that shapes everything

**File bytes never cross the Tauri IPC boundary.** The host window can only say
"these paths are shared", "approve this device", "cancel that upload". Rust
reads files from disk, streams them into the network, and writes received bytes
straight into their staging file. The window receives JSON snapshots of ids,
names, sizes and measured rates.

Consequences:

- No Base64, no whole-file buffer, no array of chunks in JavaScript.
- Uploads: the browser holds at most one chunk (`File.slice`, 8 MiB) at a time.
- Downloads: the server seeks to the offset and copies in 64 KiB frames.
- Received files are never copied twice: one staging file, then a hard link to
  the final name (the staging file is unlinked straight afterwards).

### Keeping a phone transfer alive

The transfer loop runs on Rust threads inside the app process, so "does it
continue in the background" reduces to "does the OS keep the process". Android
gets a `dataSync` foreground service with an ongoing notification and a partial
wake lock; Dart starts, redraws and stops it through `bitfast/background` and a
small pure policy object, so the notification is redrawn at most every 500 ms and
1 % of the file rather than on every poll. iOS gets the ~30 s window its app
delegate asks for. Neither platform is asked to keep a *suspended* process
working, and the resumable chunk protocol covers the rest. See
[MOBILE.md](MOBILE.md) for the platform detail and [DEVICE_TESTING.md](DEVICE_TESTING.md)
for the checks that need a phone.

## Mobile transfers

`bitfast-ffi::client::MobileClient` owns a two-worker tokio runtime; every FFI
call returns immediately and the UI polls. A transfer is an `Arc<Transfer>` in a
map keyed by id:

- **Progress** is throttled in Rust (`ProgressThrottle`, 150 ms). The snapshot
  holds `transfer_id`, `name`, direction, status, bytes, total, measured speed
  and ETA — nothing else, in particular no paths and no tokens.
- **Pause** parks the task on a notify and sets the snapshot to `Paused`; the
  partial file stays on disk and no socket is held.
- **Resume** continues from the byte count of the file on disk (download, via
  `Range`) or from the host's `missing_chunks` (upload).
- **Cancel** drops the task; the partial download remains for a later resume.
- **Checksums**: an upload's first pass hashes what it reads and the host's
  `complete` response is compared against it; a resumed upload relies on the
  host's own BLAKE3. A resumed download reports no checksum because the file was
  assembled from two passes.

## Upload lifecycle

```
POST /api/v1/uploads  ─▶ pending_approval           (auto_accept: accepted)
        │ host approves         │ host declines
        ▼                       ▼
      accepted               declined
        │ PUT chunk 0..n-1
        ▼
    in_progress ──pause──▶ (client stops; host keeps completed map)
        │                       │ PUT resumes at first missing index
        │ all chunks present    ▼
        ▼                    in_progress
   verify size + BLAKE3
        │              │ mismatch
        ▼              ▼
    completed        failed   (staging file kept for a retry)
        │
        └─ hard link into the incoming folder, never overwriting
```

State is persisted in SQLite (`uploads`, `upload_chunks`, `sessions`), so a host
restart can offer the same upload for resume. A `.part` file that has no
matching completed-upload row is never exposed as a finished file.

### Resume representation

Each upload stores its chunk map as sorted runs (`start..=end`) rather than a
row per chunk. An 8 GiB file is 1 024 chunks; a mostly-complete upload is a
handful of runs either way, so the metadata stays small no matter how often the
phone pauses. The phone asks for `missing_chunks` and sends only those, with no
overlapping requests: the engine sends one chunk at a time and waits for it.

### Safe writes

Chunks arrive as raw bodies with a strict size check (all chunks are exactly
`chunk_size` except the last). The write is positioned at `index * chunk_size`
into the staging file, and the chunk row is committed only after the bytes hit
the file — so a crash can lose a tail of bytes but never marks an incomplete
chunk as complete.

## Download path

1. The phone lists `/api/v1/files` (id, name, size, mime only).
2. It downloads `/api/v1/files/<id>`; the browser handles retries.
3. The server answers `HEAD` with the exact size and `Accept-Ranges: bytes`, and
   `GET` with `200`, or `206` for a single range (`416` when unsatisfiable,
   full body for multi-range and malformed headers).
4. Each response streams the file in 64 KiB frames, so memory stays constant.
5. Progress is throttled to one event per 150 ms per transfer.

## Events

`bitfast-core::events::HostEvent` is the single vocabulary. The server publishes
into a `tokio::sync::broadcast` bus; the Tauri bridge forwards each event to the
window as `bitfast://event`; the React app reduces them into its snapshot.

| Event | Payload |
| --- | --- |
| `SessionStarted` / `SessionStopped` / `SessionExpired` | session id, addresses |
| `PairingCodeRefreshed` | expiry |
| `DevicePending` / `DeviceApproved` / `DeviceDenied` / `DeviceRevoked` | device view |
| `SharedFilesChanged` | — |
| `UploadPending` / `UploadAccepted` / `UploadDeclined` / `UploadCancelled` | upload view |
| `UploadProgress` | `transferred_bytes`, `total_bytes`, `bytes_per_sec`, `eta_seconds` |
| `UploadCompleted` / `UploadFailed` | upload view, checksum |

Progress deliberately carries measured numbers only. Speeds are a short-window
average, ETA is derived from the current window, and both go to `null` when
there is not enough information — the UI shows "—" rather than inventing a value.

## Front-end structure

- `src/lib/api.ts` — the only HTTP binding. Same origin, no configurable base
  URL, no CDN.
- `src/lib/uploader.ts` — the engine: one chunk in flight, ≤2 retries with
  backoff, resume from `missing_chunks`, `pause()`/`resume()`/`cancel()`.
- `src/lib/desktop.ts` — the Tauri bridge; the only place that calls `invoke`.
- `mobile/` — pairing screen, session screen with Receive/Send tabs, progress
  bars, banners for stalls and background pauses.
- `src/desktop/` — host window: setup, security notice, active session,
  device approvals, shared files, transfer list.

Both front-ends share `src/lib` and `src/styles.css`; they differ only in their
entry point and root component.

## Threading

- Tokio multi-thread runtime; axum runs on it.
- Blocking file I/O (open, seek, write, hash) is kept off the async workers
  where it can block for long, using the blocking pool for hashing and
  positioned writes.
- The event bus is lock-free for readers; the session/device maps sit behind a
  `Mutex` held only for short mutations.
- The Tauri command layer owns one `Mutex<Option<LanServer>>`: at most one
  session per app instance, and stopping it takes the server out and awaits its
  shutdown.
