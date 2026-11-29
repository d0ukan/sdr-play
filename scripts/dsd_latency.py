"""Measures dsd-neo decode latency: feeds a 48k discriminator WAV in real time and
reports, for each transmission (found from the signal), how long after its start
the first decoded voice bytes come out.
Usage: python scripts/dsd_latency.py <dsd-neo.exe> <disc48k.wav> <tx_starts_s comma list> [mode...]
"""
import subprocess
import sys
import threading
import time
import wave

exe, wav, starts = sys.argv[1], sys.argv[2], [float(x) for x in sys.argv[3].split(",")]
mode = sys.argv[4:] or ["-fa"]
w = wave.open(wav)
pcm = w.readframes(w.getnframes())

p = subprocess.Popen([exe, *mode, "-i", "-", "-s", "48000", "-o", "-"],
                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
t0 = None
audio_times = []


def read_out():
    while True:
        b = p.stdout.read(320)
        if not b:
            return
        audio_times.append(time.perf_counter() - t0)


t0 = time.perf_counter()
threading.Thread(target=read_out, daemon=True).start()
step = 48000 * 2 // 50  # 20 ms
for i in range(0, len(pcm), step):
    target = t0 + (i / 2) / 48000
    now = time.perf_counter()
    if target > now:
        time.sleep(target - now)
    p.stdin.write(pcm[i:i + step])
    p.stdin.flush()
time.sleep(1.5)
p.kill()

for s in starts:
    first = next((t for t in audio_times if t >= s), None)
    print(f"  tx at {s:5.2f}s -> first voice {'-' if first is None else f'{first - s:5.2f}s later'}")
print(f"  total voice packets: {len(audio_times)}")
