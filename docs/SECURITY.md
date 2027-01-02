# Security model

## The honest summary

Bit-Fast has **two transports, and they are not equally private**:

| Mode | Who uses it | Encryption |
| --- | --- | --- |
| Browser session | Chrome/Safari opening the QR URL | **None.** Plain HTTP on your LAN. |
| Encrypted session | The native mobile app (`apps/mobile`) | **TLS 1.3**, certificate pinned from the QR code. |

**Browser sessions are not encrypted.** Traffic can be read by anyone who can
observe your Wi-Fi. That is a deliberate trade: a self-signed certificate would
greet every browser user with a security interstitial, and "click through the
scary warning" is a worse habit to teach than "use this on networks you trust".
The QR code, the host window and the phone page all say so in plain words.

**Encrypted sessions exist because a native app has no such problem.** It can
pin a certificate silently and correctly, so it gets real transport security with
no prompt: the host mints a certificate per session, its SHA-256 fingerprint
travels inside the QR payload, and the client accepts exactly that certificate.
A different certificate — another machine, a reissued one, an interception proxy
— fails the handshake before any application data moves.

The intended deployment for both modes is: your home or office LAN, a network you
control, for the minutes you need to move a file.

## Assets

| Asset | Where it lives | Protection |
| --- | --- | --- |
| Shared file contents | laptop disk | Only files the user explicitly shared are addressable, by opaque id. |
| Received file contents | laptop disk | Staged, verified, hard-linked to a free name; never overwritten. |
| Device tokens | phone cookie + host memory | 32 random bytes; the host stores only a BLAKE3 fingerprint. |
| Pairing code | QR fragment + host window | 12 chars (~60 bits), 300 s TTL, one session, host approval required. |
| Certificate fingerprint | QR payload + host window | Public by design; the pin the mobile app compares the presented certificate against. |
| Session TLS key | host memory only | Generated per session with `rcgen`, never written to disk, never logged. |
| File paths | host process only | Never sent to the phone; the API knows ids, not paths. |

## Threats and what stops them

**Someone on the same Wi-Fi opens the URL without scanning the QR.**
They see the pairing screen. Without the code they cannot even ask for approval,
and repeated guessing is rate limited per IP (10 attempts / 60 s). Without your
approval they get `401` on every API route.

**Someone photographs the QR over your shoulder.**
The code expires after 300 s, works only while this session runs, and still
requires you to press *Approve*. *New code* invalidates the old one at once.

**A malicious page on the phone tries to drive the API with the device cookie.**
State-changing requests must send `x-bitfast-request: 1` (which a cross-origin
form cannot set) and, when `Origin` is present, it must match the `Host` header.
Cookies are `HttpOnly`, `SameSite=Strict`, and `Path=/`. There is no CORS
permission grant anywhere in the server.

**A device that was approved yesterday comes back.**
Tokens are per session. Stopping the session, restarting the host, or expiring
the session clears every token and approval; the phone must pair and be approved
again. Withdrawing access from one device (`Revoke`) invalidates only its token.

**A phone asks for `../../etc/passwd` or a file it was not given.**
The API takes an opaque file id, never a path. Requested names for uploads are
sanitised: directory separators, `..`, absolute paths, control characters,
trailing dots/spaces, over-long names and Windows reserved names are all
rejected; the destination is reserved with `create_new`, so a race cannot
overwrite an existing file. Only the configured incoming folder is ever written.

**A phone uploads a huge or malformed body.**
Body limit is `chunk_size + 1 MiB`; chunk indices are bounded by the announced
chunk count; the last chunk must have the exact remaining size; the server
checks total size and BLAKE3 before renaming.

**A phone probes for other people's uploads.**
Every upload carries its owning device id; another device's upload answers
`404`, not `403`, so nothing is confirmed by probing.

**The database file leaks.**
It contains no tokens (only fingerprints), no file contents and no shared file
bytes — only metadata such as names, sizes and chunk maps.

### The encrypted (TLS 1.3) transport

- **Only TLS 1.3.** Both sides configure `with_protocol_versions(&[TLS13])`;
  downgrade is not available, and TLS 1.2 signature verification exists only
  because the rustls trait requires it.
- **Pinning, not a certificate authority.** `bitfast_core::tls::pinned_client_config`
  installs a verifier whose `verify_server_cert` compares the SHA-256 of the
  presented certificate with the pin using constant-time comparison. Chain
  building, hostname checks and expiry warnings are irrelevant: one certificate
  is accepted and every other is refused.
- **Ephemeral identity.** A new certificate is minted per session, so a pin from
  yesterday's session is worthless today and cannot be replayed against a host.
- **Loopback, RFC1918 and CGNAT only.** The pairing parser refuses an address
  outside those ranges, so a link can never point at the public internet.
- **Same authorisation on both transports.** Pairing codes, device approval,
  per-device permissions, CSRF header and rate limits are identical; TLS replaces
  the wire, not the access control.
- **The token never reaches Dart.** In the mobile app the device token lives in
  Rust memory; the Flutter side only ever sees transfer ids and progress structs.
- **Ring, deliberately.** rustls deprecates the ring provider for lacking
  post-quantum key exchange. Bit-Fast pins by fingerprint, so the key exchange
  family does not decide who is trusted; ring also keeps the build free of
  aws-lc-rs (and its C/nasm toolchain on Windows). If post-quantum key exchange
  becomes a requirement, switching providers is a one-line change plus a
  toolchain.

What pinning does **not** prove: that the host you pinned is honest. It proves
*which machine* you are talking to. And a browser session started on the same
port without encryption is exactly as readable as before — the mode is chosen at
session start and shown in the UI.

## What this does *not* protect against

- An attacker who controls the network (your AP, a hostile hotspot) reading or
  modifying **browser-session** traffic in transit. Encrypted sessions resist
  this; a stolen phone with an installed pin does not.
- An approved device that later turns hostile: approval is the trust decision,
  and TLS does not make an approved device trustworthy.
- A local attacker with access to your user account on the laptop.
- Malware on the phone.
- Anyone you approve. Approval is the trust decision; permissions limit what an
  approved device can do (download only, upload only, or both), not what it can
  read inside an approved transfer.
- Exposure to the internet. Do not port-forward. The server binds one private
  address, refuses `0.0.0.0`, and has no UPnP or NAT traversal code.

If you need to move files over a network you do not control, use an encrypted
session with the mobile app — and remember that both ends are still on the same
LAN, which is what makes pairing possible without any server on the internet.

## Operational rules baked into the code

- **No secrets in logs.** Tokens, pairing codes and full paths are never logged;
  events carry ids and byte counts. The pairing code is printed only by the
  headless CLI, because the operator needs it to type it in.
- **No third-party requests.** The phone page is embedded in the binary; there
  is no CDN, web font, analytics or error reporter. The Content-Security-Policy
  the server sends allows only the page's own origin.
- **No filesystem surface.** No route lists a directory, reads a path from a
  query string, or returns a path in a response body. The Tauri command layer
  does not accept paths for reading either — only the file-picker result of the
  host user themselves.
- **Fail closed.** A missing cookie, an unknown id, an expired code, a stopped
  session and a rate-limited IP all end in an error, never in a fallback that
  grants access.

## Reporting

This is a first release prepared without a security review. If you find a
problem, open an issue with steps to reproduce and the affected commit; do not
include tokens, pairing codes or file contents in the report.
