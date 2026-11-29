"""Replays a discriminator WAV (48k mono PCM16) into dsd-neo over stdin with --api,
subscribes to the quality/metrics/call topics and prints what arrives.
Usage: python scripts/dsd_api_quality.py <dsd-neo.exe> <disc48k.wav> [mode]
"""
import json
import socket
import subprocess
import sys
import threading
import time
import wave

PORT = 39912
exe, wav = sys.argv[1], sys.argv[2]
mode = sys.argv[3] if len(sys.argv) > 3 else "-fa"
w = wave.open(wav)
pcm = w.readframes(w.getnframes())

p = subprocess.Popen(
    [exe, mode, "-i", "-", "-s", "48000", "-o", "null", "--api", str(PORT)],
    stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
)


def feed():
    step = 48000 * 2 // 10  # 100 ms, roughly real time
    for i in range(0, len(pcm), step):
        try:
            p.stdin.write(pcm[i : i + step])
            p.stdin.flush()
        except OSError:
            return
        time.sleep(0.1)
    p.stdin.close()


threading.Thread(target=feed, daemon=True).start()
s = None
for _ in range(50):
    try:
        s = socket.create_connection(("127.0.0.1", PORT))
        break
    except OSError:
        time.sleep(0.1)
f = s.makefile("rwb")
f.readline()
f.write(b'{"id":1,"cmd":"subscribe","topics":["quality","metrics","call"]}\n')
f.flush()
seen = {}
t0 = time.time()
while time.time() - t0 < 25:
    line = f.readline()
    if not line:
        break
    msg = json.loads(line)
    kind = msg.get("type", "resp")
    seen[kind] = seen.get(kind, 0) + 1
    if kind in ("quality", "metrics") and seen[kind] in (1, 5, 40, 80):
        print(kind, json.dumps(msg)[:900])
    if kind == "call" and msg.get("slots") and seen[kind] < 4:
        print("call", json.dumps(msg)[:400])
print("counts", seen)
p.kill()
