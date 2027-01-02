# Future work

Everything here is deliberately **not** in this release. None of it is stubbed,
half-wired or hidden behind a flag: if it is on this page, the release does not
do it.

The native Flutter client (`apps/mobile`, [MOBILE.md](MOBILE.md)) and the pinned
TLS 1.3 transport left this list when the mobile milestone landed: the app pairs
by QR, pins the certificate fingerprint, and sends and receives files with all
I/O, chunking and BLAKE3 inside Rust.

| Item | Why it is not in this release | Rough shape if we build it |
| --- | --- | --- |
| **Android TV / Smart TV clients** | Different input model (remote, no touch), different file layout, and TVs rarely expose a usable browser to the LAN. | A lean web view with a focusable file list, plus casting/remote pairing. |
| **Folder sync** | Sync needs conflict resolution, deletion semantics and a watcher — a product in its own right. | Watch + manifest diff over the existing chunk protocol. |
| **QUIC transport** | Adds a transport stack and NAT/ALPN debugging for a LAN where TCP already saturates Wi-Fi. | Pluggable transport trait in `bitfast-server`. |
| **Automatic device discovery (mDNS/Bonjour)** | Nice, but adds multicast behaviour and firewall prompts; the QR code solves discovery in one scan. | Advertise `_bitfast._tcp` while a session runs. |
| **Zero-copy / `sendfile` downloads** | The current 64 KiB frames already keep memory flat; the gain is invisible next to Wi-Fi. | Platform-specific `sendfile`/`TransmitFile` behind a trait. |
| **Uninterrupted background transfers** | The mobile app keeps the screen awake and resumes from the last chunk, but neither OS lets a suspended app keep a socket. A real background mode needs iOS `URLSession` background tasks and Android `WorkManager`/foreground services, plus a background-safe Rust entry point. | Move the transfer loop behind a platform background task and persist the resume state per transfer. |
| **Saving downloads through the SAF picker** | Downloads currently land in the app's documents folder; writing to a user-chosen `content://` tree needs a persisted URI grant and a second descriptor path. | Create the destination document up front and stream into its descriptor exactly like uploads. |
| **Download resume driven from the phone UI** | The browser's own download manager already resumes with `Range`; a custom UI would duplicate it. | Custom streamed download with a persisted byte offset. |
| **Multi-host / multi-user sessions** | One host, one session is the mental model that makes the security story simple. | Session registry keyed by host id. |
| **Server-side encryption at rest** | Out of scope for a LAN transfer tool; the files land in your own folder. | Optional per-session encryption with a passphrase. |
| **Electron/tray menu, autostart, updater** | Polish that needs signing keys and release infrastructure. | Tauri updater + tray plugin. |

## Smaller things worth doing next

- A settings file that remembers the last address, port, host name and incoming
  folder (today the start screen defaults on every launch).
- A "share folder" mode that exposes a directory's files without adding them one
  by one, still with per-file ids.
- Throughput benchmark built into the app, so users can measure their own link
  without installing `iperf3`.
- A soak test: 8 h session, three phones, repeated pause/resume, watching RSS.
- Accessibility pass on the host window (focus order, labels, reduced motion).
