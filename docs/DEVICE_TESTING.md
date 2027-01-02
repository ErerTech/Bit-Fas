# Device testing

Everything in CI stops at the edge of the phone. `flutter analyze`, `flutter test`,
`cargo ndk` and `flutter build apk` prove that the app compiles, that the bridge
cross-compiles for arm64 and that the assembled manifest contains the foreground
service — they cannot open a camera, show a notification, or keep a socket alive
with the screen off. **This file is the part only a human with a phone can do.**

Nothing in this repository claims these checks pass. If you run them, paste the
result table into the pull request so the claim becomes true.

## What you need

- The host on the same Wi-Fi as the phone, started in native mode:
  ```bash
  cargo run -p bitfast-server --bin bitfast-dev -- --bind 0.0.0.0 --port 47823 --native
  ```
- The app installed on the phone:
  ```bash
  cd apps/mobile
  ./scripts/prepare_platforms.sh --with-rust
  flutter run --release        # debug builds keep the socket in a debuggable
                               # process; measure with --release
  ```
- A file worth transferring (at least 200 MB, so the transfer outlives the
  screen timeout), a small text file, and — for T11 — a file in a cloud provider
  (Google Drive, OneDrive) that has never been downloaded to the phone.

## The matrix

| | Android 10 (API 29) | Android 13 (API 33) | Android 14 (API 34) | iOS 16+ |
| --- | --- | --- | --- | --- |
| Pairing | required | required | required | required |
| Receive | required | required | required | required |
| Send | required | required | required | required |
| Screen off | **required** | **required** | **required** | best effort |
| App swiped away | **required** | **required** | **required** | not supported |
| Notification visible | yes (no runtime prompt) | after the prompt | after the prompt | n/a |
| Provider file (T11) | **required** | **required** | **required** | **required** |

"Required" means a release that fails it is broken. "Best effort" means the
platform does not promise it (see the iOS section of `docs/MOBILE.md`).

## Checks

Each check lists what to do and what must happen. A check that behaves
differently is a finding — write down what you saw; do not adjust the doc to
match the phone.

### T1 — Pair by QR
Open Bit-Fast on the host, tick **Encrypted session (native app)**, press the
pairing button, then in the app press **Scan** and point at the QR.
**Expected:** the app asks the host for approval (the host shows a pending
device), the user approves, and the Receive screen lists the shared files. The
app shows the fingerprint it pinned.

### T2 — Pair by pasting the link
Copy the `bitfast://pair?…` link from the host and paste it into the app's
**Paste link** field.
**Expected:** identical outcome to T1. This is the fallback when a camera is
unavailable or the QR is too small.

### T3 — Refuse a browser link
Paste an `http://…` link into the same field.
**Expected:** the app refuses before connecting, with a message that the browser
link is not encrypted. Nothing is sent to the host.

### T4 — Wrong fingerprint
Edit one character of the `fp=` value in the pasted link.
**Expected:** pairing fails with a TLS/pin error; the host's log shows a
handshake attempt that was rejected. The app must not fall back to an
unverified connection.

### T5 — Receive a large file
Download the 200 MB file from T0.
**Expected:** progress moves at a plausible speed, the file lands in the app's
Documents/Bit-Fast folder with the same bytes (compare the BLAKE3 the app shows
with `b3sum` on the host).

### T6 — Screen off mid-transfer (Android, **required**)
Start a receive, then lock the screen and wait two minutes with the phone in
your pocket or face-down.
**Expected:** the ongoing notification keeps updating with the screen off, the
transfer completes, the notification disappears, and the checksum still matches.
A failure here means the foreground service was not started or was stopped by
the system; check `adb logcat | grep -i transfer` and
`adb shell dumpsys activity services com.bitfast.bitfast_mobile`.

### T7 — Swipe the app away mid-transfer (Android, **required**)
Start a receive, then swipe Bit-Fast out of the recents list.
**Expected:** the notification stays, the transfer finishes on its own (the
service is not `stopWithTask`), and re-opening the app shows the completed
transfer. If the app *cannot* show the finished transfer, that is expected: the
Rust transfer state died with the process only if the process died — say so
plainly rather than describing it as resumable.

### T8 — Pause, resume, cancel
Pause a running transfer for 30 s, resume it, then cancel another one.
**Expected:** pause parks the transfer (speed drops to zero, the notification
stops moving), resume continues from the same byte count, cancel stops it and
marks it Cancelled with no checksum. Cancelling the *last* transfer removes the
notification.

### T9 — Resume after a kill
Download a large file, force-stop the app from Android settings at ~50 %, then
re-open and download the same file again.
**Expected:** the second download resumes from the bytes on disk instead of
starting over. The final file is byte-identical. Note that a resumed download
reports no checksum — that is by design (`docs/ARCHITECTURE.md`).

### T10 — Send a file
Press **Send**, choose a local file, wait for it.
**Expected:** the host verifies BLAKE3 and reports the file as received. The
phone never copies the file: watch free space before and after — it must not
change by the file's size.

### T11 — Send a provider file
Choose a file that lives in Google Drive/OneDrive and has never been downloaded.
**Expected:** either the transfer works (the provider streams through the open
descriptor) or the app refuses with the "provider does not report a size"
message. Both are acceptable; silently transferring garbage is not. Record which
one your device does.

### T12 — Notifications on Android 13+
Install fresh, pair, and start a transfer **without** granting the notification
permission.
**Expected:** the permission prompt appears at pairing; if it is denied, the
transfer still runs and finishes (only the notification is hidden). Denying must
never crash or block a transfer.

### T13 — Backgrounded upload (Android, **required**)
Start a send of the 200 MB file and press Home.
**Expected:** same as T6: the upload completes with the screen off. This is the
case the foreground service exists for; an upload that stalls when the app is
backgrounded is the exact bug this milestone was meant to prevent.

### T14 — Unpair and re-pair
Disconnect in the app, then pair again.
**Expected:** the notification is gone after disconnecting, the host forgets the
device, and pairing again works without restarting the host.

### T15 — iOS background window (best effort)
Start a receive on an iPhone, press the Home indicator, wait.
**Expected:** the transfer continues for a short while (about 30 seconds) and
then stops with an error when the system suspends the app. Note how long it
survived and whether the app offered to retry on return. This is the honest
limit described in `docs/MOBILE.md`; a background `URLSession` transfer is
listed in `docs/FUTURE_WORK.md`.

## Failure notes worth capturing

| Symptom | Likely cause |
| --- | --- |
| Transfer dies when screen turns off | foreground service did not start; look for `MissingPluginException` or an `AndroidRuntimeException` about foreground starts in logcat |
| Notification missing on Android 13+ | `POST_NOTIFICATIONS` denied — expected, not a bug |
| Pairing works but the file list is empty | the host is not sharing anything, or the session was started without `--native` |
| `SSL` / pin error on pairing | the QR is from an older session; certificates are per session |
| Camera shows a black preview | another app holds the camera; kill it and reopen |

## Results template

Copy this into the pull request (or a new issue) and fill it in:

```
Device:            <model>, <Android/iOS version>, build <fingerprint>
Host:              <OS>, bitfast-dev --native, <Wi-Fi band>
Date:              <yyyy-mm-dd>

T1  pair by QR             pass / fail  <note>
T2  pair by link           pass / fail  <note>
T3  refuse http link       pass / fail  <note>
T4  wrong fingerprint      pass / fail  <note>
T5  receive 200 MB         pass / fail  <note>
T6  screen off mid-flight  pass / fail  <note>
T7  swipe away             pass / fail  <note>
T8  pause/resume/cancel    pass / fail  <note>
T9  resume after kill      pass / fail  <note>
T10 send local file        pass / fail  <note>
T11 send provider file     pass / fail  <note>
T12 notifications denied   pass / fail  <note>
T13 backgrounded upload    pass / fail  <note>
T14 unpair and re-pair     pass / fail  <note>
T15 iOS background window  pass / fail  <note>
```
