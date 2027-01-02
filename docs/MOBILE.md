# Mobile app (Flutter + Rust)

Bit-Fast has two kinds of phone client:

| Client | Transport | Who it is for |
| --- | --- | --- |
| Phone web page (`apps/desktop/mobile`, served by the host) | **plain HTTP**, unencrypted | Quick "open the QR in Chrome" transfers on a network you trust |
| Native app (`apps/mobile`, this document) | **TLS 1.3**, certificate pinned from the QR code | Real transfers: encrypted, resumable, no browser warnings |

The native app talks to the host through the Rust core. Dart never opens a
socket, never chunks a file, never hashes one, and never holds file contents.

```
Flutter screen
   │  path / fd / transfer id / small progress structs
   ▼
dart:ffi  ──►  crates/bitfast-ffi  (C ABI + safe Rust API)
                     │
                     ▼
               crates/bitfast-core  (pairing, fingerprints, chunking, BLAKE3, range)
                     │  tokio-rustls, pinned verifier
                     ▼
               host: crates/bitfast-server over TLS 1.3
```

## How pairing and pinning work

1. The host starts a session with **“Serve this session encrypted (TLS 1.3)”**.
   It mints a fresh self-signed certificate for that session and computes its
   SHA-256 fingerprint.
2. The QR code encodes
   `bitfast://pair?ip=…&port=…&code=…&fp=<64 hex chars>` — address, one-time
   pairing code and fingerprint.
3. The app hands that string to Rust (`bf_client_new`), which rejects anything
   that is not the `bitfast://` form. A plain `http://` browser link has no
   fingerprint, so there would be nothing to pin.
4. `bf_client_start_pairing` connects with a rustls client whose certificate
   verifier accepts **exactly one** fingerprint (`Fingerprint::matches`, constant
   time). A different certificate — another machine, a MITM proxy, an expired
   reissue — fails the handshake before a single byte of application data moves.
5. The pairing code is posted once over that connection; the host shows the
   device for approval. Until the host approves, the app shows *waiting for
   approval* and polls every 700 ms.
6. On approval the host sets a device cookie. The app keeps the token in Rust
   memory only; it never reaches Dart, a log or a crash report.

No certificate authority is involved and none is trusted. TLS 1.3 only; the
crypto provider is `ring`, chosen explicitly so Android, iOS and desktop use the
same code path.

### What pinning does *not* protect against

- A host that is already compromised. The pin proves *which* machine you are
  talking to, not that the machine is honest.
- Someone who photographs the QR code and pairs first. The host still has to
  approve the device, and the code is single-use with a 300 s lifetime.
- Traffic analysis: sizes and timings are still visible on the network.

## Files: how bytes stay in Rust

| Direction | Dart passes | Rust does |
| --- | --- | --- |
| Download | file id + destination path | streams the body to that path, 256 KiB at a time, resumable with `Range`, BLAKE3 while writing |
| Upload | path, **or** an OS file descriptor | opens/reads the file, announces the upload, PUTs 8 MiB chunks, resumes from the host's `missing_chunks`, BLAKE3 compared with the host's on completion |

There is no code path where a `Uint8List` of file data crosses the boundary. The
C ABI has no `*const u8` + length parameter for payloads at all; the only byte
buffers in the structs are strings.

### Android: SAF without copying

`MainActivity.pickFile` opens `ACTION_OPEN_DOCUMENT`, asks the provider for the
document size and name, and calls `detachFd()` on the `ParcelFileDescriptor`. The
raw descriptor number goes to Rust, which reads it with `tokio::fs::File` and
closes it when the transfer ends. A 20 GB file on a cloud provider is never
materialised in the app.

Bounded fallback: a provider that reports no size cannot be chunked, because the
host has to know the total before accepting an upload. The app then refuses with
`unknown_size` and asks the user to save the file locally first, instead of
silently copying gigabytes into cache. Descriptors that cannot seek are streamed
in a single pass and restart from zero if interrupted (a seekable one resumes).

### iOS: security-scoped resources

`AppDelegate.pickFile` uses `UIDocumentPickerViewController(asCopy: false)`,
starts the security scope, opens the file and passes the POSIX descriptor to
Rust. The scope is held while the descriptor is open. Screen sleep is disabled
during a foreground transfer with `isIdleTimerDisabled`.

## Background execution

The sockets, the chunk loop and the hashing all live in Rust, inside the app's
process. So "can the transfer continue in the background" is really "will Android
or iOS keep this process alive" — and the two answers are very different.

### Android: a foreground service

`TransferService` (declared with `foregroundServiceType="dataSync"` and started
over the `bitfast/background` channel) runs for exactly as long as a transfer is
moving:

- An ongoing notification shows the file name and a progress bar scaled to 1000
  steps, because `setProgress` takes an `Int` and a 6 GB file overflows one.
- A `PARTIAL_WAKE_LOCK` is held so the CPU does not park between chunks and stall
  TCP until the next alarm.
- The service is **not** `stopWithTask`, so swiping Bit-Fast out of the recents
  list does not throw away a transfer that is nearly done.
- It is `START_NOT_STICKY`: if the process dies, the Rust transfer died with it,
  and a restarted service would show a notification for something that no longer
  exists. The next download resumes from the bytes on disk instead.
- With the service holding the process, the screen no longer has to stay on.

Android 13+ needs `POST_NOTIFICATIONS` for the ongoing notification to be visible.
The app asks when pairing succeeds; denying it hides the notification but does
**not** stop the transfer. Android 12+ refuses to start a foreground service from
the background, so the service is started from the UI while the app is in front —
if the start fails anyway, Dart falls back to keeping the screen on and says so
through `BackgroundTransferPolicy.isDisabled`.

### iOS: about thirty seconds

There is no equivalent. The app delegate asks for the extra execution time
(`beginBackgroundTask`) when a transfer is active, which is usually enough to
finish the last chunk, and stops asking when the app returns. `UIBackgroundModes`
is deliberately *not* declared: `processing` would need a `BGProcessingTask` that
reopens the socket and `fetch` is for short periodic work — declaring either
would promise something the app does not do. A background `URLSession` transfer
is the real fix and is listed in [FUTURE_WORK.md](FUTURE_WORK.md).

### Either way

- If the OS suspends the app, the transfer fails with a resumable error and the
  partial file stays on disk. Starting the same download again sends a `Range`
  request from the byte count of the file already written; an upload asks the host
  which chunks it already has.
- A paused transfer is not merely "not sending": the Rust task is parked on a
  notify and holds no socket, so it can stay paused for hours — and a pause
  releases the foreground service, so no notification sits there for nothing.

## Platform limits, honestly stated

| Limit | Detail |
| --- | --- |
| iOS build | Needs macOS with Xcode and a signing identity. Nothing in this repository can produce an iOS binary on Linux; CI does not try. |
| iOS on device | Requires an Apple developer team for the bundle id; the simulator needs none. |
| Android emulator | x86_64 `.so` is built by `prepare_platforms.sh` only when `cargo-ndk` is installed. |
| Camera | The QR scanner needs camera permission. The app is usable without it by pasting the link. |
| Very large selections | Providers that report no size are refused rather than copied (see above). |
| Android TV / Samsung / LG / DLNA / folder sync / mDNS / QUIC | Out of scope for this milestone. |
| Background transfers | Android: yes, via the `dataSync` foreground service (verified to build and package, never run on a phone). iOS: the ~30 s window above, nothing more. |
| Foreground service verification | The Kotlin is compiled by `flutter build apk` and the merged manifest is asserted to contain the service in CI. Whether the service actually keeps a socket alive with the screen off is a **device check** — `docs/DEVICE_TESTING.md` T6/T13. |

## Local setup

Prerequisites: the Flutter SDK (stable channel), an Android SDK + NDK for device
builds, and the Rust toolchain.

```bash
# 1. Generate android/ and ios/ and lay the Bit-Fast glue on top
apps/mobile/scripts/prepare_platforms.sh            # add --with-rust to build the .so

# 2. Build the Rust bridge for the device you will run on
#    (needs: cargo install cargo-ndk && rustup target add aarch64-linux-android)
cargo ndk -t arm64-v8a -o apps/mobile/android/app/src/main/jniLibs build --release -p bitfast-ffi

# 3. Run it
cd apps/mobile
flutter pub get
flutter run                        # or: flutter build apk --debug
```

Checks that do not need a device:

```bash
cd apps/mobile
flutter analyze --no-fatal-infos   # blocking in CI (errors + warnings)
flutter test                       # formatters + FFI struct layouts + state mapping
```

The `flutter` CI job runs exactly those, then cross-compiles
`libbitfast_ffi.so` for arm64 (the runner image ships an NDK) and builds a debug
APK that bundles it. It cannot build for iOS; that needs a Mac.

Status of that job on this branch: `flutter analyze`, `flutter test`,
`cargo ndk … -p bitfast-ffi` and `flutter build apk --debug` all pass. Nothing
here has run on a physical phone.

### Trying it on one machine

```bash
# Host: an encrypted session on the loopback interface
cargo run -p bitfast-server --bin bitfast-dev -- --bind 127.0.0.1 --port 47823 --native

# The printed bitfast:// link is what the app scans (or paste it into the app).
# Approve the device in the host window, then download a shared file from the
# Receive tab.
```

The loopback interface is accepted by the pairing parser (it allows loopback,
RFC1918 and CGNAT addresses only), which is what makes single-machine testing
possible.

## Regenerating the bindings

`crates/bitfast-ffi/src/client.rs` is written to be `flutter_rust_bridge`
friendly — plain structs, `u64` ids, no generics, no byte arrays — so codegen can
be added later without reshaping the API. The C ABI in `src/capi.rs` and the Dart
bindings in `apps/mobile/lib/src/bridge/bindings.dart` are hand-written on
purpose: they build with nothing but `cargo` and `flutter` installed, which
matters for contributors and for CI images where codegen is unavailable.
`apps/mobile/test/bridge_abi_test.dart` pins the struct layouts
(`BfProgress` 80 bytes, `BfFile` 32, `BfFileList` 16 on 64-bit) so a field added
on one side fails the Flutter job rather than misreading memory on a phone.
