# Testing

## Commands

```bash
cargo test -p bitfast-core          # 122 unit tests, no network, no Tauri
cargo test -p bitfast-server        # 27 unit + 19 HTTP/TLS integration tests
cargo test -p bitfast-ffi           # 5 unit + 10 bridge integration tests (TLS, files)
cargo test --workspace              # everything, including the Tauri crate's build
cargo fmt --all -- --check          # blocking in CI: run `cargo fmt --all` first
cargo clippy -p bitfast-core -p bitfast-server -p bitfast-ffi --all-targets -- -D warnings

cd apps/desktop
npm run typecheck                   # tsc --noEmit over both front-ends and tests
npm test                            # vitest run: 32 tests
npm run build                       # desktop bundle + phone bundle

cd apps/mobile
flutter analyze --no-fatal-infos    # blocking in CI (errors and warnings)
flutter test                        # 39 tests: formatters, FFI layout, transfer
                                    # state, background-transfer policy + channel
python3 scripts/check_platform_glue.py   # manifest, plist, installed platform glue
```

> The phone bundle must exist before `cargo build` compiles `bitfast-server`,
> because it is embedded with `include_dir!`. Run `npm run build:mobile` first.

CI runs the same Rust suites on `windows-latest` as well, because the
finalization path differs per platform (a Windows rename refuses to replace an
existing file); both the Linux and the Windows job pass. The Tauri crate is built
on Ubuntu only - it needs WebKit/GTK and a real window - so a Windows desktop
build is not covered.

## What the Rust suites cover

### `bitfast-core` (unit, 108)

| Module | Behaviour under test |
| --- | --- |
| `tokens` | pairing code alphabet/length/uniqueness, case and separator insensitivity, TTL expiry, constant-time comparison, token length and non-repetition |
| `sanitize` | normal names kept, traversal and absolute paths rejected, unsafe characters replaced, trailing dots/spaces stripped, Windows device names escaped, extension-preserving truncation, atomic `create_new` reservation, unique-name suffixes |
| `chunks` | run-length chunk map: insert/merge, duplicate chunks idempotent, missing-chunk reporting, boundary indices, a zero-byte file has no chunks and rejects every index |
| `range` | missing header, explicit and open-ended ranges, clamping, suffix ranges, unsatisfiable (`416`), invalid headers ignored, multi-range served whole, whitespace tolerance |
| `progress` | speed needs two samples, windowed averaging, ETA from measured speed, counter reset, 150 ms throttle |
| `db` | insert/read-back, chunk map persistence, duplicate ids, resumable lookup keyed by device+size+key, completed uploads not resumable, in-flight uploads marked interrupted after restart, settings round-trip, file-backed reopen |
| `fsutil` | positioned writes without shifting, duplicate writes idempotent, staging file never reused, parent directories created, a completed staging file is installed with its exact bytes and its `.part` removed, an existing user file is never replaced (the upload takes the next free name), a failed install leaves no placeholder behind |
| `checksum` | BLAKE3 over a file and over a stream, mismatch detection |
| `shared` | share/list, id resolution, directories and missing files refused, removal, clear |
| `session` | pairing requires a valid code, expired code refused, pending device has no access, approval issues a working token, revoke kills the token, deny blocks, stop invalidates everything, refreshing the code invalidates the old one, single-instance sessions, device key/name validation, bounded pending queue, tokens not exposed in views |
| `uploads` | approval before chunks, auto-accept, a zero-byte upload completes with the empty BLAKE3 digest and no chunk writes, completion installs the file and reports a checksum, a pre-existing user file survives completion untouched while the upload gets a suffixed name, no staging file or zero-byte placeholder is left behind, missing chunks fail completion, wrong chunk length rejected without touching disk, duplicate chunks idempotent, checksum mismatch reported, resume after recovery reports missing chunks, recovery drops rows whose staging file vanished, traversal names rejected |

### `bitfast-server` (HTTP integration, 15)

Each test builds a host on an ephemeral port with a temp database and drives it
through `tower::ServiceExt`, so the real router, middleware and file system are
exercised:

1. `pairing_requires_approval_before_any_api_access`
2. `a_wrong_pairing_code_is_rejected`
3. `an_expired_pairing_code_is_rejected`
4. `a_guessed_device_cookie_is_rejected`
5. `state_changing_requests_need_the_request_header`
6. `cross_origin_state_changes_are_rejected`
7. `uploads_can_be_refused_per_device`
8. `shared_files_download_with_ranges`
9. `upload_round_trip_verifies_the_checksum`
10. `wrong_chunk_sizes_and_indices_are_rejected`
11. `interrupted_uploads_resume_after_a_host_restart`
12. `stopping_the_session_invalidates_every_token`
13. `health_and_index_need_no_pairing`
14. `uploads_of_other_devices_are_invisible`
15. `a_zero_byte_upload_downloads_as_an_empty_file` (zero-length body, `HEAD` length 0, `416` on every range)

### `bitfast-ffi` (unit 5 + bridge integration 10)

The bridge suite is the mobile app's end-to-end proof without a phone. Each test
starts a **real** encrypted session with `bitfast-server` on loopback, then drives
`MobileClient` exactly as Flutter does:

- the pairing link carries the fingerprint the host actually presents, and a link
  with a different pin never completes the handshake;
- a plain `http://` browser link is refused before any connection is attempted;
- pairing approves the device, lists the host's files, and downloads one, byte for
  byte, with the BLAKE3 the Rust side computed while writing;
- a download resumes from a partial file and still ends up identical;
- an upload by path is verified against the host's own BLAKE3, and an upload by
  **file descriptor** (the Android/iOS path) lands intact;
- pause/cancel are bridged to the transfer and the reported state is `Paused`
  then `Cancelled`, with speed and ETA cleared;
- unknown transfer ids return errors instead of panicking;
- `capi` unit tests cover the string helpers, the ABI version, the refusal of a
  browser link, and the `#[repr(C)]` layout of every struct Dart mirrors
  (`BfFile` 32 bytes, `BfFileList` 16, `BfProgress` 72 on 64-bit).

### Flutter (39 tests, no device)

`flutter test` covers what does not need a phone: byte/speed/ETA formatting, the
pairing-link classifier, FFI struct sizes and status codes, transfer-state
mapping and progress fractions, plus the background-transfer policy (when to
start, redraw and stop the Android service — with an injected clock, so the
"at most every 500 ms and 1 %" rule is pinned) and the channel wrapper with a
mocked `MethodChannel` (arguments, a missing plugin, a platform error).

`scripts/check_platform_glue.py` parses the Android manifest and the iOS
`Info.plist` and asserts the declarations the Dart side relies on: the
`dataSync` foreground service, `POST_NOTIFICATIONS`, the wake lock, the camera
and local-network usage strings, and — after `prepare_platforms.sh` — that the
generated tree holds our copies instead of the `flutter create` defaults.

### Front-end (vitest, 32)

| File | Covers |
| --- | --- |
| `tests/format.test.ts` | byte/rate/duration formatting, ETA text, "—" when unknown |
| `tests/api.test.ts` | request header only on state changes, error mapping to `ApiError`, `410 session_stopped` vs `401 not_paired` classification, unreachable-host message, non-JSON bodies, encoded download URLs, chunk upload via fetch |
| `tests/device.test.ts` | device key persistence and validation |
| `tests/uploader.test.ts` | one chunk in flight, pause/resume, resume from `missing_chunks`, retry with backoff, cancel, no duplicate chunks, progress reporting, a zero-byte file completes without a chunk, a mid-upload 410 stops all requests, a mid-upload 401 pauses instead of failing |

## Manual checks that still need real hardware

The Rust suites above run in CI on Linux. The checks below cannot be automated
(no phone, no Wi-Fi, no second machine) and must be run before calling a release
good:

- [ ] Start the host on a private address; the QR renders and the printed URL
      opens on an Android phone (Chrome) and an iPhone (Safari).
- [ ] Pairing shows "waiting for approval" until *Approve* is pressed; a denied
      device is locked out; *Revoke* cuts an approved device off mid-session.
- [ ] Multi-GB upload from the phone: watch host memory stay flat (Activity
      Monitor / `ps -o rss=`) — it should not grow with file size.
- [ ] Pause mid-upload, resume: the byte counter continues from where it stopped
      and the host's completed-chunk count does not go backwards.
- [ ] Kill the host app during an upload, restart it, share the same file again:
      the phone offers to resume and only the missing chunks are sent.
- [ ] Download a large shared file, interrupt the transfer (airplane mode), turn
      Wi-Fi back on and resume from the browser's download list.
- [ ] Lock the iPhone during a transfer and confirm the documented behaviour:
      the transfer stalls, and resuming works after unlocking.
- [ ] Stop the session and confirm the phone's next request fails with a clear
      "session stopped" message rather than hanging.
- [ ] Try a filename with `../`, a reserved Windows name, an emoji and a 300
      character name; confirm the received file name is safe and readable.
- [ ] Two phones at the same time: one cannot see or resume the other's uploads.

## The mobile CI job

`.github/workflows/ci.yml` runs a `flutter` job on every pull request:

1. `prepare_platforms.sh` generates `android/`+`ios/` and installs the file-picker
   glue this repository owns.
2. `flutter pub get`, `flutter analyze --no-fatal-infos`, `flutter test`.
3. `cargo ndk -t arm64-v8a build --release -p bitfast-ffi` when the runner has an
   NDK, which is the only place the bridge is compiled for a phone CPU. It
   succeeded on Ubuntu's preinstalled NDK; the debug APK bundles the result.
4. `flutter build apk --debug`, which compiles `MainActivity.kt` and
   `TransferService.kt` for real, then a check that the **merged** manifest still
   contains the service with `foregroundServiceType="dataSync"` and its
   permissions. The APK is uploaded as `bit-fast-android-debug`.

**Not covered:** an iOS build (needs macOS, Xcode and a signing identity), any
run on a physical device, camera permissions, the foreground service actually
keeping a socket alive with the screen off, and the platform channel itself (no
unit test can open a SAF picker, a `UIDocumentPickerViewController` or post a
notification). The Swift in `AppDelegate.swift` is never compiled here; it is
checked structurally and nothing more.

**What replaces CI for those:** [DEVICE_TESTING.md](DEVICE_TESTING.md) — a
15-check matrix for a human with a phone, with an empty results table to paste
into the pull request. Nothing in this repository claims those checks pass until
someone fills it in.

## Known gaps in this round

- The Rust suites were **written and syntax-checked but not executed** in the
  environment where this release was assembled (no `cargo`, no crates.io). The
  first thing to run on a real machine is `cargo test -p bitfast-core -p bitfast-server`.
- No end-to-end browser automation: `tools/dev-harness/server.mjs` exercises the
  phone client against a mock backend, which validates the UI and the HTTP
  shapes but not the Rust implementation.
- No soak test yet (hours-long session, many devices). The session cap is 12 h
  and the device cap is 32; neither has been observed under load.
