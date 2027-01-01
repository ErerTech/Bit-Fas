# Benchmarking

**Policy: no performance claims without measurements from the machine in
question.** Bit-Fast ships no "100× faster" badge and no fixed MB/s figure,
because the number that matters is produced by your Wi-Fi, your disk and your
phone — not by the code. This document is the procedure to produce that number.

## What limits a transfer

| Layer | Typical range | How to measure |
| --- | --- | --- |
| Wi-Fi link (5 GHz, good signal) | hundreds of Mbit/s | `iperf3` between laptop and phone (see below) |
| Wi-Fi link (2.4 GHz / far from AP) | tens of Mbit/s | same |
| Laptop storage write | 20 MB/s (USB 2.0 stick, spinning disk) … 2+ GB/s (NVMe) | `dd` / `fio` |
| Phone storage read | varies widely, often the real bottleneck for uploads | phone-side benchmark apps |
| Browser JS + HTTP overhead | single-digit % at 8 MiB chunks | compare `curl` on the laptop vs the phone |

If the link is 300 Mbit/s (≈ 37 MB/s) the best you can expect is about 37 MB/s
minus overhead. Seeing 30–35 MB/s means the code is not the problem.

## Baselines first

```bash
# 1. Storage: sequential write to the incoming folder, direct I/O
mkdir -p ~/Bit-Fast/Incoming
dd if=/dev/zero of=~/Bit-Fast/Incoming/bench.bin bs=8M count=256 oflag=direct status=progress
sync && rm ~/Bit-Fast/Incoming/bench.bin

# 2. Storage: sequential read (drop caches where you are allowed to)
fio --name=read --filename=~/Bit-Fast/Incoming/bench.bin --rw=read --bs=8M --size=2G --direct=1

# 3. Network: phone as client, laptop as server
#    (iperf3 is a separate tool; the point is to know your link ceiling)
iperf3 -s                                  # on the laptop
#    then, from the phone, run an iperf3 client against <laptop-ip>
```

## Measuring Bit-Fast itself

### Download (laptop → phone)

1. Share a file large enough to run for ≥ 30 s — for example a 2 GiB video —
   and pair the phone.
2. Start a stopwatch at the first byte; download the file in the phone browser.
3. Record: duration, file size, `size / duration`, phone's reported Wi-Fi band.
4. Repeat three times; report the median, not the best run.

The host window shows the same transfer with its own speed and ETA; if the two
numbers disagree by a lot, you are looking at browser buffering, not throughput.

### Upload (phone → laptop)

1. Pick a large file on the phone, approve it on the host, and watch the
   progress pane.
2. Record the average bytes/s at completion (the phone shows it, and the
   completion response carries `average_bytes_per_sec`).
3. Repeat with the screen kept on and the page in the foreground — this is the
   documented operating mode. Background numbers are meaningless because the OS
   throttles the tab.

### Loopback (code ceiling, no Wi-Fi)

```bash
# pair once with the CLI or the app, then reuse the cookie
curl -s -c jar.txt -X POST http://127.0.0.1:47823/api/v1/pair \
     -H 'content-type: application/json' -H 'x-bitfast-request: 1' \
     -d '{"code":"<code>","device_key":"bench","device_name":"curl","platform":"cli"}'
curl -s -b jar.txt http://127.0.0.1:47823/api/v1/files          # find <id>
curl -s -b jar.txt -o /dev/null -w '%{speed_download} B/s\n' \
     http://127.0.0.1:47823/api/v1/files/<id>
```

This measures disk + server + hashing without the network. If loopback is slow,
the problem is storage — a cold page cache shows it clearly.

## Recording results

| Field | Example |
| --- | --- |
| Date, commit | `2026-01-04`, `a1b2c3d` |
| Laptop / OS | ThinkPad T14, Ubuntu 24.04 |
| Phone / browser | Pixel 7, Chrome 132 |
| Router / band / distance | Wi-Fi 6 AP, 5 GHz, same room |
| Link ceiling (`iperf3`) | 480 Mbit/s (≈ 60 MB/s) |
| Storage write (`dd`) | 1.9 GB/s NVMe |
| File size, type | 2.0 GiB, single `.mp4` |
| Upload average | 41.2 MB/s (median of 3) |
| Download average | 46.8 MB/s (median of 3) |
| Loopback | 780 MB/s |
| Notes | Upload stalls if the screen locks after ~90 s |

Report the median of three runs, the link ceiling and the storage numbers
alongside your result; a throughput number without them is not comparable to
anyone else's.

## Interpreting results

- **Both directions ≈ link ceiling** → the implementation is not the bottleneck;
  nothing here needs optimising.
- **Upload much slower than download** → phone storage read speed, or the phone
  throttling the tab. Check the phone is on mains power and the screen is on.
- **Falls off a cliff after N seconds** → the phone suspended the page. That is
  the documented iOS/Android foreground limitation, not slowness.
- **Loopback slow but phone fast** → storage was cold during the loopback run;
  repeat after a warm-up, or accept the disk figure.
- **Many small files slower than one big file** → expected: per-transfer setup,
  hard links and checksum work are per file.
