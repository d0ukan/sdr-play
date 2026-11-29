"""Feeds PCM16 noise into dsd-neo over stdin and reports what it prints.

Used to learn dsd-neo's stdin/stdout behaviour before wiring it into the app.
Usage: python scripts/dsd_pipe_test.py <dsd-neo.exe> [extra args...]
"""
import random
import struct
import subprocess
import sys
import threading
import time

exe = sys.argv[1]
extra = sys.argv[2:]
args = [exe, "-fa", "-i", "-", "-s", "48000", "-o", "-", "-J", "tools/dsd-events.log", *extra]
print("cmd:", " ".join(args))
p = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)

out_bytes = 0
err_lines = []


def read_out():
    global out_bytes
    while chunk := p.stdout.read(4096):
        out_bytes += len(chunk)


def read_err():
    for line in p.stderr:
        err_lines.append(line.decode(errors="replace").rstrip())


threading.Thread(target=read_out, daemon=True).start()
threading.Thread(target=read_err, daemon=True).start()

block = b"".join(struct.pack("<h", int(random.gauss(0, 3000))) for _ in range(4800))
t0 = time.time()
try:
    while time.time() - t0 < 3:
        p.stdin.write(block)
        p.stdin.flush()
        time.sleep(0.1)
    p.stdin.close()
except BrokenPipeError:
    print("stdin closed by dsd-neo")
time.sleep(1)
p.kill()
print("exit:", p.poll(), "stdout bytes:", out_bytes)
print("stderr lines:", len(err_lines))
for line in err_lines[:40]:
    print("  |", line)
