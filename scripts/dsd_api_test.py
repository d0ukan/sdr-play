"""Starts dsd-neo with --api, feeds noise on stdin, subscribes to the call topic
and prints what the API sends. Usage: python scripts/dsd_api_test.py <dsd-neo.exe>
"""
import json
import random
import socket
import struct
import subprocess
import sys
import time

PORT = 39911
exe = sys.argv[1]
p = subprocess.Popen(
    [exe, "-fa", "-i", "-", "-s", "48000", "-o", "-", "--api", str(PORT)],
    stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
)
block = b"".join(struct.pack("<h", int(random.gauss(0, 3000))) for _ in range(4800))
for _ in range(5):
    p.stdin.write(block)
    p.stdin.flush()
    time.sleep(0.1)

s = None
for _ in range(20):
    try:
        s = socket.create_connection(("127.0.0.1", PORT), timeout=2)
        break
    except OSError:
        time.sleep(0.2)
if s is None:
    print("API connect failed")
    p.kill()
    sys.exit(1)

f = s.makefile("rwb")
print("welcome:", f.readline().decode().strip()[:300])
f.write(b'{"id":1,"cmd":"subscribe","topics":["call","status"]}\n')
f.flush()
s.settimeout(0.3)
t0 = time.time()
while time.time() - t0 < 2:
    p.stdin.write(block)
    p.stdin.flush()
    try:
        line = f.readline()
        if line:
            msg = json.loads(line)
            print("msg:", json.dumps(msg)[:300])
    except (socket.timeout, TimeoutError):
        pass
p.kill()
