# Bit-Fast

Move files directly between your laptop and the phones on the same Wi-Fi.
The laptop is the host: it shows a QR code, the phone opens a web page, and the
two of them transfer bytes over the local network. No account, no cloud, no
upload to a third party, no phone app to install.

```
   phone browser  ──────  http://192.168.1.24:47823  ──────  laptop
   (Chrome/Safari)          local network only              (Tauri + Rust)
        │                                                      │
        ├── scans QR → asks to pair ─────────────────────────▶ host approves
        ├── downloads shared files  ◀────────  Range/HEAD streaming
        └── uploads files in 8 MiB chunks ─────▶  verified, hard-linked into place
```

**Status: 0.1.0, first release.** Read [Verification status](#verification-status)
before you rely on it — it says exactly what was executed and what was not.

---

## Contents

- [What it does](#what-it-does)
- [Requirements](#requirements)
- [Build and run](#build-and-run)
- [Using Bit-Fast](#using-bit-fast)
- [QR pairing guide](#qr-pairing-guide)
- [Security model in one page](#security-model-in-one-page)
- [iPhone and browser background limits](#iphone-and-browser-background-limits)
- [Firewall and Wi-Fi troubleshooting](#firewall-and-wi-fi-troubleshooting)
- [Benchmarking](#benchmarking)
- [Tests](#tests)
- [Mobile app (Flutter + Rust)](docs/MOBILE.md)
- [Local smoke test](docs/LOCAL_SMOKE_TEST.md)
- [Verification status](#verification-status)
- [Project layout](#project-layout)
- [Not in this release](#not-in-this-release)
- [License](#license)

---

## What it does

| Feature | Behaviour |
| --- | --- |
| Host a session | Pick one private LAN address and a port (default `47823`), start sharing, stop any time. Stopping drops every pairing code, token and approval immediately. |
| Pair a phone | QR code containing the local URL plus a random 12-character code, or type the address and code by hand. The code expires after 300 s and can be reissued. |
| Approve devices | A phone that pairs appears in the host window with its name and platform. It gets nothing until you approve it, and you choose whether it may download, upload, or both. |
| Download files | You add files (file picker or drag-and-drop), the phone lists them with name and size, and downloads them with `HEAD` and range support so a dropped download resumes where it stopped. |
| Upload files | The phone picks files, announces name and size, waits for your approval (or auto-accepts if you turned that on), then sends 8 MiB chunks that are written straight into a staging file. |
| Progress | Live bytes, speed and ETA on both sides, sampled every 150 ms by the host. |
| Pause / cancel | The phone can pause and resume, cancel, and resume again after a reload, a browser restart or a host restart. You can decline, cancel or revoke at any time. |
| Encrypted sessions | Starting a session with “Serve this session encrypted” switches the same API to TLS 1.3 with a certificate minted per session. Its SHA-256 fingerprint goes into the QR code, and the mobile app pins it: a different certificate fails the handshake before any data moves. Browser clients keep the plain-HTTP mode and the UI says so. |
| Integrity | The finished upload is checked for exact size and BLAKE3 checksum, then hard-linked to its final name — the bytes are already complete, so the name never shows a partial file. Downloads are in place from the start, so nothing is copied twice. |
| Safe handling | Names are sanitised, path traversal is blocked, existing files are never overwritten, and only files you explicitly shared are reachable. |

## Requirements

- **Rust 1.77+** with `cargo` (the Tauri build also needs the platform webview
  prerequisites: `webkit2gtk-4.1` and `libayatana-appindicator` on Linux,
  Xcode command line tools on macOS, WebView2 on Windows).
- **Node.js 20+** with npm (only to build the two front-ends).
- Laptop and phone on the **same Wi-Fi/LAN**, with client isolation disabled.
- A modern browser on the phone: Chrome/Edge/Firefox, or Safari 15+ on iOS.

## Build and run

### 1. Install the front-end toolchain once

```bash
cd apps/desktop
npm ci                 # or: npm install
npm run build:mobile   # writes crates/bitfast-server/mobile-web/ — required, see note
cd ../..
```

> **Order matters.** The phone client is embedded into the Rust binary at
> compile time (`include_dir!`), so `npm run build:mobile` must run **before**
> `cargo build` / `npm run tauri build`. Re-run it whenever you change
> `apps/desktop/mobile/`.

### 2. Run the headless host (fastest way to try it)

```bash
cargo run -p bitfast-server --bin bitfast-dev -- --share ~/Pictures/holiday.jpg
```

The terminal prints the pairing code and the addresses it is listening on, and
accepts these commands:

```
devices                 list paired devices, their state and permissions
approve <id>            let a pending device in (upload and download)
deny <id>               reject a pending device
revoke <id>             withdraw access from an approved device
uploads                 list uploads and their state
accept <id> / decline <id> / cancel <id>
share <path>            add another file to share
newcode                 issue a fresh pairing code
status                  addresses, code expiry, counters
stop / quit
```

Useful flags: `--bind <ip>`, `--port <n>`, `--host-name <name>`,
`--incoming <dir>`, `--db <file>`, `--auto-accept`, `--ephemeral` (temporary
database, removed on exit).

### 3. Run the desktop app

```bash
cd apps/desktop
npm run tauri dev      # development window with hot reload
npm run tauri build    # release bundle: .deb/.AppImage, .dmg/.app, .msi
```

The desktop app is a thin shell: it sends paths, ids and settings to Rust and
receives progress snapshots. File bytes never travel over the Tauri IPC.

### 4. Regenerate icons (only when the artwork changes)

```bash
python3 scripts/make-icons.py     # needs Pillow
```

## Using Bit-Fast

1. **Start a session.** Choose the network address the phone can reach (the
   window lists your private addresses and marks the one it thinks is the Wi-Fi
   one). Optionally change the port, the host name and the folder where received
   files land (`~/Bit-Fast/Incoming` by default).
2. **Share files.** *Add files…* or drag files onto the window. Removing a file
   from the list stops it being downloadable immediately.
3. **Pair a phone.** Scan the QR with the phone camera, or open the printed
   address in the phone browser and type the 6-group pairing code.
4. **Approve the device** in the host window. Pick *download only*, *upload
   only*, or both.
5. **Transfer.** On the phone, *Receive* lists your shared files — tapping one
   downloads it. *Send* picks files from the phone and shows their progress;
   pause and resume are always available.
6. **Stop** when you are done. Every device is disconnected and every token is
   invalidated.

Received files are written to the incoming folder, in a hidden
`.bitfast-partial/` staging area until they are complete and verified, then
installed under their final name with ` (2)` style suffixes if that name is
taken. The install is a hard link onto a free name, so an existing file is never
replaced on Windows or on Unix, and the staging file is removed afterwards. On
filesystems without hard links (exFAT/FAT32 sticks, some network shares) the
name is claimed with `create_new` and the staging file is moved onto that empty
placeholder instead — see `fsutil::install_completed` for the full reasoning.

## QR pairing guide

- The QR encodes `http://<private-ip>:<port>/#p=<code>`. The pairing code lives
  in the URL fragment, so it is not sent in the HTTP request line or in any
  `Referer` header — the page reads it locally and posts it once.
- The code is 12 characters from an unambiguous alphabet (no `O/0`, `I/1`), is
  valid for **300 seconds**, and only works for the session that issued it.
- **The host must approve.** Scanning alone grants nothing: the phone shows
  "waiting for the laptop to approve this device" until you press *Approve*.
- Reloading the phone page after approval keeps working — the browser holds a
  device cookie whose value is only meaningful while that session runs.
- *New code* invalidates the old one immediately (for example if the QR was
  photographed by someone else).
- Do **not** use `127.0.0.1` or `localhost` in the address you give the phone;
  the window refuses to bind to `0.0.0.0` for the same reason, and points out
  that a loopback address is unreachable from another device.

## Security model in one page

Full detail: [docs/SECURITY.md](docs/SECURITY.md).

- **Plain HTTP, trusted network only.** Traffic is not encrypted. Anyone who can
  observe your Wi-Fi can read the bytes, and anyone who reaches the port and has
  the pairing code plus your approval can connect. Bit-Fast says so in the host
  window and on the phone page — and it does not pretend otherwise, because
  self-signed TLS in a browser means a scary interstitial for every user.
- **No port forwarding, no UPnP, no NAT traversal.** The server binds one
  private address, on the LAN only. Do not expose it to the internet.
- **Short-lived pairing, explicit approval, instant invalidation.** Random
  32-byte device tokens (stored only as BLAKE3 fingerprints), CSRF-style request
  header plus origin checking, per-IP rate limiting on pairing, and full
  teardown on stop, code refresh, or expiry.
- **No filesystem access for the phone.** The API only knows the ids of files
  you shared and of that device's own uploads. Names are sanitised; traversal
  (`..`, absolute paths, control characters, reserved Windows names) is
  rejected; received files never overwrite anything.
- **No cloud, no telemetry, no external JS.** The phone page is served from the
  laptop and has no third-party script, font, CDN or analytics request.
  Logs contain ids and byte counts, never tokens, file contents or full paths.

## iPhone and browser background limits

iOS suspends JavaScript in a background tab, and Safari can drop a hanging
request when it decides the page is idle. Android Chrome is friendlier but also
throttles background tabs. Bit-Fast therefore assumes **the phone page stays in
the foreground** while a transfer runs:

- Keeping the screen on and the page visible is the only reliable way to
  transfer large files on iPhone. If you lock the screen or switch apps, expect
  the transfer to stall.
- **Pause is explicit, resume is reliable.** If a transfer stalls or you pause
  it, the phone keeps the completed-chunk map from the host. *Resume* continues
  from the first missing chunk — it never re-sends chunks the host already has,
  and a `.part` staging file means a partial upload is never mistaken for a
  finished one.
- A page reload, a browser restart, or a restart of the host all keep the
  session resumable, provided the session is still running on the host. After a
  host restart the phone re-pairs (the QR code is still valid) and the
  interrupted upload is offered for resume in the phone's *Send* list.
- Background uploading in a native iOS app is out of scope for this release
  ([docs/FUTURE_WORK.md](docs/FUTURE_WORK.md)).

## Firewall and Wi-Fi troubleshooting

| Symptom | Likely cause | What to do |
| --- | --- | --- |
| Phone shows "Cannot reach the laptop" | Host firewall blocks the port | Allow the app (or `bitfast-dev`) on the **private/local** network profile. Linux: `sudo ufw allow 47823/tcp`. macOS: allow the app when prompted in *Privacy & Security → Firewall*, or add it in *Firewall Options*. Windows: allow the app on *Private networks* in the Defender Firewall prompt. |
| QR opens but the page never loads | Phone and laptop on different networks (e.g. phone on cellular, laptop on Wi-Fi) | Join the same SSID. Turn off mobile data on the phone if your carrier uses a private DNS/VPN that pulls it off-LAN. |
| Page loads, pairing says "unknown network address" | You are using the wrong address (VPN, VM, Docker bridge, or loopback) | Pick the address in the host window that belongs to your Wi-Fi adapter (`192.168.x.x`, `10.x.x.x`, `172.16–31.x.x`). Disconnect VPNs that claim the default route. |
| Guest Wi-Fi / "client isolation" | The AP blocks device-to-device traffic | Use a network without client isolation, or the laptop's own hotspot. |
| Works, then dies after a few minutes | Session expired (12 h cap) or the code expired (300 s) | Press *New code* and re-pair; the transfer itself is resumable. |
| Phone upload stalls when the screen locks | iOS/Android background throttling | Keep the page in the foreground; resume when you come back. |
| Very slow transfers | Wi-Fi band, channel, or storage limits | See [Benchmarking](#benchmarking) and measure rather than guess. |
| Port already in use | Another process on `47823` | Change the port in the start screen (or `--port` for the CLI). |

Diagnostics that do not leak secrets:

```bash
curl -s http://<ip>:47823/health                 # {"ok":true,...}
curl -sI http://<ip>:47823/                        # should be 200 text/html
ss -ltnp | grep 47823                             # is it listening, and on which address
BITFAST_LOG=debug cargo run -p bitfast-server --bin bitfast-dev -- ...   # verbose host log
```

## Benchmarking

Bit-Fast makes **no performance promises**. Wi-Fi is the bottleneck long before
this code is, and the storage in a laptop varies by orders of magnitude. Measure
your own hardware:

```bash
# storage floor: sequential write to the incoming folder
dd if=/dev/zero of=~/Bit-Fast/Incoming/bench.bin bs=8M count=256 oflag=direct status=progress

# host throughput on loopback (upper bound, no Wi-Fi involved)
time curl -s -o /dev/null http://127.0.0.1:47823/api/v1/files/<id>   # after pairing
```

Then repeat the same transfer from the phone and compare. See
[docs/BENCHMARKING.md](docs/BENCHMARKING.md) for a repeatable procedure, the
numbers to record, and a template for reporting results. Rules of thumb:
a 5 GHz band with a clean channel is much faster than 2.4 GHz; a USB 2.0 stick
or a spinning disk caps uploads well below the network; large single files
outperform many small ones.

## Tests

```bash
# Rust: bitfast-core unit tests, bitfast-server unit + HTTP integration tests,
# and the mobile bridge suite (real TLS session, real downloads and uploads)
cargo test -p bitfast-core -p bitfast-server -p bitfast-ffi
cargo fmt --all -- --check
cargo clippy -p bitfast-core -p bitfast-server -p bitfast-ffi --all-targets -- -D warnings

# Front-end: type check, then 32 unit tests
cd apps/desktop
npm run typecheck
npm test

# Mobile app: analyse, then the pure-Dart tests (formatters, FFI struct layouts)
cd apps/mobile
flutter analyze --no-fatal-infos
flutter test
```

What the tests cover (mapped to the requirements): pairing-code expiry and
reuse, unapproved/cookie-forged access, per-device permissions, filename and
path sanitisation, chunk index/size boundaries, duplicate chunks, partial and
interrupted writes, resume state across a host restart, upload completion with
size and BLAKE3 verification, cross-platform install of the finished file without replacing a file the user
already has, zero-byte uploads and empty-file downloads
(`HEAD` length 0, `416` on every range), `Range`/`HEAD` downloads including
invalid ranges, session stop invalidating every token, and CSRF/origin checks.

[docs/TESTING.md](docs/TESTING.md) lists each test and the manual checks that
still need a real phone.

## Verification status

Honest summary of what was executed where, for this commit:

| Area | Status |
| --- | --- |
| Rust compile, tests and lints | Run by CI (`.github/workflows/ci.yml`) on Ubuntu: `cargo check`/`cargo test`/`cargo build` for all three crates, `cargo clippy -D warnings` for the Rust crates, and the Tauri crate against real WebKit/GTK. macOS builds and the Tauri window are **not** covered. |
| Rust tests on Windows | `cargo test -p bitfast-core -p bitfast-server -p bitfast-ffi` (122 core unit + 27 server unit + 19 HTTP/TLS integration + 5 bridge unit + 9 bridge integration) and `cargo build -p bitfast-server --bin bitfast-dev` pass on `windows-latest`; this is what exercises the Windows file-install path. The Tauri app is not built there, so a Windows *desktop app* is still unverified. |
| Rust test suites | 122 `bitfast-core` unit, 27 `bitfast-server` unit, 19 HTTP/TLS integration, 5 `bitfast-ffi` unit and 10 bridge integration tests (real socket, real files, real TLS handshakes) — run on Linux and on Windows in CI. |
| TLS pinning | `bitfast-core` fingerprint parsing/matching tests, `bitfast-server` tests that run a **real** TLS handshake (pinned success, mismatched pin rejected) and a companion test proving the browser transport stays plain HTTP. |
| Mobile bridge end to end | `crates/bitfast-ffi/tests/bridge.rs` starts an encrypted session, pairs, downloads, resumes, uploads by path and by file descriptor, and pauses/cancels — all through the same API the Flutter app calls. |
| Flutter app | `flutter analyze` (errors and warnings blocking), 39 `flutter test` cases, the platform-glue check, an arm64 `libbitfast_ffi.so` cross-build and a debug APK — all in CI. |
| Android background transfers | `TransferService` (`foregroundServiceType="dataSync"`) is compiled by `flutter build apk` and asserted present in the **merged** manifest. Whether it really keeps a socket alive with the screen off is untested — that is `docs/DEVICE_TESTING.md` T6/T13. |
| Flutter on a phone | **Not verified.** No device, no camera, no SAF picker, no notification ever posted, and no iOS build in this environment. `docs/DEVICE_TESTING.md` is the 15-check matrix for whoever has the hardware. |
| iOS | **Not built.** Requires macOS with Xcode and a signing identity; nothing here can produce that binary. |
| Front-end type check | `tsc --noEmit` — passed locally and in CI. |
| Front-end unit tests | `vitest run` — 32/32 passed locally and in CI. |
| Front-end production builds | `vite build` (desktop) and `vite build --config vite.mobile.config.ts` — passed; CI fails if the committed phone bundle in `crates/bitfast-server/mobile-web/` is stale. |
| Encrypted sessions | The host mints a certificate per session and serves the same API over TLS 1.3; the desktop checkbox, the fingerprint panel and the `bitfast-dev --native` flag all path into the same code. The desktop UI itself was only type-checked, not clicked through. |
| Formatting | The tree is rustfmt-clean and CI is **blocking** on `cargo fmt --all -- --check` (passing). Note that the formatter itself was run through the rustfmt wasm port (`@dprint/rustfmt`) in the authoring environment, which has no Rust toolchain; the blocking check in CI is the authority. |
| Phone client against an HTTP server | Exercised against `tools/dev-harness/server.mjs`, a **mock** backend that speaks the same routes (pairing, files, chunked upload, completion). Useful for UI work; it does not move real files and its checksums are fake. |
| Real device transfers | **Not verified.** No phone, no Wi-Fi, no compiled server in this environment. Treat "works with my phone" as untested until you run it. |

## Project layout

```
crates/bitfast-core/        protocol-independent logic
  sanitize, tokens, chunks, range, progress, fsutil, checksum
  shared, session, db (SQLite), uploads, events, error
crates/bitfast-ffi/         mobile bridge: C ABI + safe Rust client for the app
  client (pairing, transfers, progress), http (pinned HTTP/1.1), capi (extern "C")
crates/bitfast-server/      axum HTTP/TLS server + embedded phone client
  net, qr, assets, auth, state, server, paths, routes/*
  src/bin/bitfast-dev.rs    headless host with a terminal control loop
  mobile-web/               built phone client (generated by npm run build:mobile)
apps/mobile/                Flutter client (dart:ffi over bitfast-ffi)
  lib/                      screens, controller, bindings
  platform/                 Android SAF + foreground service, iOS security-scoped
                            glue: the hand-written edge the script installs
apps/desktop/               Tauri v2 + React host window
  src/                      host UI (setup, devices, shared files, transfers)
  mobile/                   the page served to phones
  src-tauri/                Rust commands bridging the UI and the server
  tests/                    vitest suites
tools/dev-harness/          mock backend for UI work (not the product)
docs/                       architecture, security, testing, benchmarking, roadmap
scripts/make-icons.py       icon generation
```

More detail: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Not in this release

Documented as future work, not stubbed: Android TV / Smart TV clients, folder
sync, QUIC transport, automatic device discovery (mDNS), zero-copy/`sendfile`
paths, DLNA casting, and background transfers on iOS (Android has them via a
foreground service; iOS needs a background `URLSession`)
(suspended apps lose their sockets; the mobile client resumes from the last
chunk instead). The native Flutter client itself is described in
[docs/MOBILE.md](docs/MOBILE.md). See [docs/FUTURE_WORK.md](docs/FUTURE_WORK.md).

## License

MIT.
