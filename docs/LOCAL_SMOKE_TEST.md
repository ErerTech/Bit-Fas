# Local smoke test

Everything here uses synthetic files on your own network. **Bit-Fast serves plain
HTTP on the local network: the traffic between the phone and the laptop is not
encrypted.** Use it only on a Wi-Fi network you trust, and avoid sensitive files
on public or guest networks.

Nothing in this document has been verified on a phone or a LAN by the project
itself — it is the checklist a maintainer should run on real hardware.

## Requirements

- Rust 1.77+ with `cargo` and `rustfmt`.
- Node.js 20+ with npm (only for the two front-ends).
- A phone on the same Wi-Fi as the laptop, with client isolation disabled.
- Tauri's platform prerequisites, if you want the desktop window rather than the
  headless host:
  - **Linux:** `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`,
    `libayatana-appindicator3-dev`, `librsvg2-dev`, `libxdo-dev`, `build-essential`,
    `pkg-config`.
  - **macOS:** Xcode command line tools.
  - **Windows:** WebView2 runtime and the Visual Studio C++ build tools.

## 1. Build and run the checks

```bash
git clone <repo> && cd Bit-Fas

# The phone client is embedded in the server binary at compile time, so build it
# before anything that compiles Rust.
cd apps/desktop
npm ci
npm run build          # build:desktop + build:mobile
npm run typecheck
npm test
cd ../..

cargo fmt --all -- --check
cargo clippy -p bitfast-core -p bitfast-server --all-targets -- -D warnings
cargo test -p bitfast-core -p bitfast-server
```

`cargo test` for the whole workspace also compiles the Tauri crate, which needs
the platform webview libraries listed above.

## 2. Start a sharing session

Desktop window:

```bash
cd apps/desktop && npm run tauri dev      # or: npm run tauri build, then run the bundle
```

Headless host (no GUI needed):

```bash
mkdir -p ~/bitfast-test
head -c 26214400 /dev/urandom > ~/bitfast-test/sample-25MiB.bin   # synthetic file

cargo run -p bitfast-server --bin bitfast-dev -- \
  --share ~/bitfast-test/sample-25MiB.bin \
  --incoming ~/bitfast-test/incoming
```

Available flags, exactly as implemented: `--bind <ip>`, `--port <n>`,
`--host-name <name>`, `--incoming <dir>`, `--db <file>`, `--share <path>`
(repeatable), `--auto-accept`, `--ephemeral`.

Pick the **private LAN address** the phone can reach (`192.168.x.x`, `10.x.x.x`,
`172.16–31.x.x`). Loopback will not work from a phone, and `0.0.0.0` is refused on
purpose. Allow the port through the firewall if the OS asks
(Linux: `sudo ufw allow 47823/tcp`; Windows: allow on *private* networks; macOS:
*Privacy & Security → Firewall*).

Auto-accept uploads is **off by default**; leave it off for this test so every
file shows its name and size before you accept it.

## 3. Manual checks

### Pairing and approval

1. Scan the QR code shown on the laptop (the URL contains a 12-character code in
   its fragment). The phone should say it is waiting for approval.
2. Confirm nothing works yet: the phone cannot list or send files until you press
   **Approve** on the laptop.
3. Approve, then confirm the file list appears.
4. Deliberately try a wrong code once — the phone must report an invalid code and
   the laptop must not show a pending device.

### Upload (phone → laptop) and checksum

1. Pick `sample-25MiB.bin` on the phone, approve it on the laptop.
2. Watch the progress, speed and ETA on both screens.
3. Compare checksums. The phone and the desktop both show the final BLAKE3 value;
   compare it with a local calculation:

```bash
python3 -m pip install --user blake3
python3 - <<'PY' ~/bitfast-test/incoming/sample-25MiB.bin
import blake3, sys
h = blake3.blake3()
with open(sys.argv[1], "rb") as f:
    for block in iter(lambda: f.read(1 << 20), b""):
        h.update(block)
print(h.hexdigest())
PY
cmp ~/bitfast-test/sample-25MiB.bin ~/bitfast-test/incoming/sample-25MiB.bin && echo "identical"
```

A zero-byte file must also work: it uploads without any chunk being sent and its
checksum is `af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262`.

### Download (laptop → phone)

1. Share a file from the laptop; it must appear in the phone's **Receive** list.
2. Download it and compare the checksum as above.
3. Files you did not share must not be listed, and any other file id must 404.

### Interrupt and resume

1. Start a large upload; after a few seconds turn on airplane mode (or stop the
   Wi-Fi) and watch the phone report the interruption.
2. Restore the network and press **Resume**. Progress must continue from where it
   stopped — the laptop shows the same completed-chunk count, not zero.
3. Harder variant: `Ctrl-C` the host mid-upload, restart it with the **same
   `--db`** file, pair and approve the phone again, then choose the same file.
   Only the missing chunks should be sent.

### Cancellation

1. Start an upload and press **Cancel** on the phone.
2. The laptop's staging folder must be empty again:

```bash
ls -A ~/bitfast-test/incoming/.bitfast-partial
```

### Session shutdown

1. Stop the session (`stop` in the headless host, or the Stop button).
2. The phone must report that the session ended or stopped and offer reconnection
   — not hang, and not keep showing live buttons.
3. If only the device was revoked (`revoke <id>`), the phone must show **awaiting
   host approval** instead: the session is still running, so that is a different
   message and the transfer stays resumable.

## 4. Command-line cross-checks (optional)

The phone client is the intended user, but the same API can be driven with
`curl` for a precise look at status codes:

```bash
HOST=http://192.168.1.24:47823

# Pair (approve in the UI, then poll for the cookie)
curl -s -c jar.txt -X POST $HOST/api/v1/pair \
  -H 'content-type: application/json' -H 'x-bitfast-request: 1' \
  -d '{"code":"<CODE>","device_key":"cli-device-key","device_name":"curl","platform":"cli"}'
curl -s -b jar.txt -c jar.txt $HOST/api/v1/pair/<request_id>

# Health and session
curl -s $HOST/health
curl -s -b jar.txt $HOST/api/v1/session

# Range requests on a shared file
curl -s -D - -o /dev/null -b jar.txt -H 'Range: bytes=0-1023' $HOST/api/v1/files/<id>
ls -l                                         # 206 + Content-Range: bytes 0-1023/<size>
curl -s -D - -o /dev/null -b jar.txt -H 'Range: bytes=999999999-' $HOST/api/v1/files/<id>
                                              # 416 + Content-Range: bytes */<size>
curl -s -D - -o /dev/null -b jar.txt -H 'Range: bytes=abc' $HOST/api/v1/files/<id>
                                              # 200, full body (invalid header ignored)

# Unapproved device
curl -s -o /dev/null -w '%{http_code}\n' $HOST/api/v1/session          # 401 not_paired
# After stopping the session
curl -s -b jar.txt $HOST/api/v1/session                                # 410 session_stopped
```

Never paste pairing codes, cookies or QR images into an issue.

## What this cannot tell you

- Throughput belongs to that one laptop, phone and access point; do not
  generalise it.
- iOS/Android background behaviour differs: keeping the page in the foreground is
  the documented operating mode.
- Anything you did not run by hand above is unverified.
