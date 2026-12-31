# Future work

Everything here is deliberately **not** in 0.1.0. None of it is stubbed,
half-wired or hidden behind a flag: if it is on this page, the release does not
do it.

| Item | Why it is not in this release | Rough shape if we build it |
| --- | --- | --- |
| **Native Flutter apps (Android/iOS)** | A second full client multiplies the test surface and the release work; the browser client already covers both platforms with zero install. | Reuse the same HTTP contract; the Flutter client becomes another device type in `bitfast-core::session`. |
| **Android TV / Smart TV clients** | Different input model (remote, no touch), different file layout, and TVs rarely expose a usable browser to the LAN. | A lean web view with a focusable file list, plus casting/remote pairing. |
| **Folder sync** | Sync needs conflict resolution, deletion semantics and a watcher — a product in its own right. | Watch + manifest diff over the existing chunk protocol. |
| **QUIC transport** | Adds a transport stack and NAT/ALPN debugging for a LAN where TCP already saturates Wi-Fi. | Pluggable transport trait in `bitfast-server`. |
| **Automatic device discovery (mDNS/Bonjour)** | Nice, but adds multicast behaviour and firewall prompts; the QR code solves discovery in one scan. | Advertise `_bitfast._tcp` while a session runs. |
| **Zero-copy / `sendfile` downloads** | The current 64 KiB frames already keep memory flat; the gain is invisible next to Wi-Fi. | Platform-specific `sendfile`/`TransmitFile` behind a trait. |
| **TLS / HTTPS mode** | A self-signed certificate means a warning interstitial on every phone; a real certificate needs a domain and internet. | Local CA generated at first run plus an installable profile, opt-in. |
| **Background transfers in a native client** | Browsers cannot do this; it needs a native app with background tasks (iOS `URLSession` background, Android `WorkManager`). | Native client + resumable uploads over the existing chunk API. |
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
