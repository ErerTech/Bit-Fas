# Milestone 1 — vertical slice

**Scope:** a laptop starts a sharing session, shows a QR code, and a phone on
the same Wi-Fi opens a local page to upload a file or download a file the laptop
explicitly selected — with host approval, bounded-memory streaming, and session
shutdown that cuts access.

This page maps every milestone requirement to the code that implements it and
the test that proves it. Everything listed as "implemented" is present in this
commit; everything under [Status](#status) says what has been executed.

## Requirement → implementation → test

| Milestone requirement | Implementation | Test |
| --- | --- | --- |
| Rust/Axum server that starts and stops from the desktop app | `crates/bitfast-server/src/server.rs` (`start_session`, `LanServer::stop`, watchdogs); Tauri commands `start_session` / `stop_session` in `apps/desktop/src-tauri/src/commands.rs` | `stopping_the_session_invalidates_every_token` |
| Local web page served by the server, no CDN or cloud | `crates/bitfast-server/src/assets.rs` embeds `mobile-web/` (`include_dir!`); `routes/client.rs` serves it with a strict CSP; the phone bundle is built from `apps/desktop/mobile/` | `health_and_index_need_no_pairing`, `assets::tests::*` |
| Random expiring token in the QR, required for transfers | `crates/bitfast-core/src/tokens.rs` (12-char code, 300 s TTL, 32-byte device tokens stored as BLAKE3 fingerprints); QR payload `http://ip:port/#p=CODE` from `qr.rs`; `auth.rs` middleware gates every API route | `pairing_codes_are_unique_and_well_formed`, `tickets_expire_after_their_ttl`, `an_expired_pairing_code_is_rejected`, `a_guessed_device_cookie_is_rejected`, **`the_pairing_code_is_not_a_transfer_credential`** |
| Host approval before upload or download | `session.rs` (`request_device` → pending, `approve(can_upload, can_download)`), `state.rs::approve_device`, `uploads.rs::request/approve` for per-file approval | `pairing_requires_approval_before_any_api_access`, `uploads_can_be_refused_per_device`, `upload_requires_approval_before_chunks` |
| Upload streamed to a staging file, bounded memory | 8 MiB chunks from `File.slice` in the browser; server writes each chunk with a positioned write into `<Incoming>/.bitfast-partial/<id>.part` (`uploads.rs::write_chunk`, `fsutil::write_all_at`); the final name appears only after size + BLAKE3 verification | **`partial_uploads_stream_into_a_staging_file`**, `complete_writes_the_file_and_reports_a_checksum`, `wrong_chunk_length_is_rejected_without_touching_disk`, `writes_at_offsets_without_shifting` |
| Download streaming, `HEAD` and byte ranges | `routes/files.rs` (`head`, `download`), `file_stream` with 64 KiB frames, `range.rs` parser, `Range` → `206`, unsatisfiable → `416` | `shared_files_download_with_ranges`, `explicit_ranges`, `unsatisfiable_ranges`, `invalid_ranges_are_ignored_not_fatal`, `end_is_clamped_to_the_file_size` |
| Desktop UI: address, QR, devices, progress | `apps/desktop/src/desktop/*` (setup, active session, device panel, shared files, transfers); Tauri bridge `apps/desktop/src/lib/desktop.ts` + `bridge.rs` events | typecheck + `tests/*.test.ts`; no UI automation |
| Mobile page: pick a download or send an upload | `apps/desktop/mobile/*` (pairing, pending, Receive/Send tabs, progress, pause/cancel) | `tests/uploader.test.ts`, `tests/api.test.ts`, mock harness |
| Filename sanitisation, traversal protection, clear errors | `sanitize.rs` (`sanitize_filename`, `reserve_destination`), `error.rs` (`ApiError` codes + messages), `path` containment checks | `rejects_paths_and_traversal`, `escapes_windows_device_names`, `reserve_destination_is_atomic`, `rejects_path_traversal_names`, `containment_check` |
| Session shutdown invalidates access | `session.rs::stop` drops codes, tokens and approvals; `server.rs` watchdog and `stop()`; `auth.rs` re-checks on every request | `stopping_the_session_invalidates_every_token`, `stopping_invalidates_everything`, `revocation_kills_the_token` |
| Labelled as unencrypted, trusted LAN only | Warning panel in the desktop window (`SecurityNotice.tsx`), `transport.encrypted = false` plus a warning string in `/api/v1/session`, footer note on the phone page, README and `docs/SECURITY.md` | `pairing_requires_approval_before_any_api_access` asserts `transport.encrypted == false` |

## Explicitly *not* in this milestone

Nothing here is stubbed or shown in the UI: native mobile apps, mDNS discovery,
QUIC, DLNA/TV clients, folder sync. See [FUTURE_WORK.md](FUTURE_WORK.md).

One note in the other direction: the repository **already contains more than
this slice** — SQLite-backed resume metadata, chunk-map resume after a host
restart, auto-accept uploads, multiple shared files, device permission editing
and an 11-test-plus HTTP suite. That code is exercised by the same tests and is
left in place (the instruction was to preserve working code). If you want a
strict slice, the resumable part is `db.rs` + `chunks.rs` + `uploads.rs::request`
resume lookup, and the phone-side resume UI in `mobile/components/SendTab.tsx`.

## Status

| Check | Result |
| --- | --- |
| `npm run typecheck` (both front-ends) | passed |
| `npm test` (vitest) | 28/28 passed |
| `npm run build:desktop`, `npm run build:mobile` | passed; phone bundle embedded in `crates/bitfast-server/mobile-web/` |
| Phone UI against the mock backend (`tools/dev-harness/server.mjs`) | pairing → files → chunked upload → completion verified with curl |
| `cargo fmt --check`, `cargo test`, `cargo clippy`, `cargo build` | **not run**: this environment has no Rust toolchain and no crates.io access. All Rust was syntax-parsed and import/method-checked statically; 103 core + 23 server unit + 16 HTTP integration tests are written but unexecuted |
| Real phone on a real Wi-Fi | **not tested** |

## Running the slice

```bash
cd apps/desktop && npm ci && npm run build:mobile && cd ../..

# headless host (no Tauri build needed)
cargo run -p bitfast-server --bin bitfast-dev -- --share ~/some-file.pdf

# desktop app
cd apps/desktop && npm run tauri dev

# tests
cargo test -p bitfast-core -p bitfast-server
cd apps/desktop && npm test && npm run typecheck
```
