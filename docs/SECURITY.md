# Security model

## The honest summary

Bit-Fast serves **plain HTTP over your local network**. It is not encrypted.
Traffic can be read by anyone who can observe your Wi-Fi, and the phone trusts
whatever certificate-free connection it gets. This is a deliberate trade: a
self-signed certificate would greet every user with a browser security
interstitial on first contact, and "click through the scary warning" is a worse
habit to teach than "use this on networks you trust".

The intended deployment is: your home or office LAN, a network you control, for
the minutes you need to move a file. The UI states this on the start screen and
again on the phone page.

## Assets

| Asset | Where it lives | Protection |
| --- | --- | --- |
| Shared file contents | laptop disk | Only files the user explicitly shared are addressable, by opaque id. |
| Received file contents | laptop disk | Staged, verified, hard-linked to a free name; never overwritten. |
| Device tokens | phone cookie + host memory | 32 random bytes; the host stores only a BLAKE3 fingerprint. |
| Pairing code | QR fragment + host window | 12 chars (~60 bits), 300 s TTL, one session, host approval required. |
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

## What this does *not* protect against

- An attacker who controls the network (your AP, a hostile hotspot) reading or
  modifying traffic in transit.
- A local attacker with access to your user account on the laptop.
- Malware on the phone.
- Anyone you approve. Approval is the trust decision; permissions limit what an
  approved device can do (download only, upload only, or both), not what it can
  read inside an approved transfer.
- Exposure to the internet. Do not port-forward. The server binds one private
  address, refuses `0.0.0.0`, and has no UPnP or NAT traversal code.

If you need an untrusted network, do not use this release; the TLS/HTTPS mode is
listed in [FUTURE_WORK.md](FUTURE_WORK.md).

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
