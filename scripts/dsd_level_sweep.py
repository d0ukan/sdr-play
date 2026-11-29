"""Sweeps the dsd-neo input level (and optional carrier squelch) on a recording,
using the reference discriminator, to find what decodes best.
Usage: python scripts/dsd_level_sweep.py <file.iq> <vfo_offset_hz> <dsd mode e.g. -fs>
"""
import re
import subprocess
import sys

import numpy as np
from numpy.fft import fft, fftfreq, ifft

path, offset, mode = sys.argv[1], float(sys.argv[2]), sys.argv[3]
fs = 2_400_000
raw = np.fromfile(path, dtype=np.uint8).astype(np.float32) - 127.5
iq = (raw[0::2] + 1j * raw[1::2]) / 127.5
t = np.arange(len(iq)) / fs
iq *= np.exp(-2j * np.pi * offset * t)
X = fft(iq)
X[np.abs(fftfreq(len(iq), 1 / fs)) > 6500] = 0
y = ifft(X)[::50]
d = np.angle(y[1:] * np.conj(y[:-1])) * 48000 / (2 * np.pi)
# carrier power per 10 ms for squelch
pw = np.abs(y[1:]) ** 2
blk = 480
pblk = np.repeat(pw[: len(pw) // blk * blk].reshape(-1, blk).mean(1), blk)
d = d[: len(pblk)]
floor = np.percentile(pblk, 10)
on = pblk > floor * 30  # ~15 dB over noise
d -= np.median(d[on])

for squelch in (False, True):
    for scale in (4000, 7000, 10000, 15000, 26000):
        x = d / 5000 * scale
        if squelch:
            x = np.where(on, x, 0)
        pcm = np.clip(x, -32768, 32767).astype("<i2")
        p = subprocess.run(
            ["tools/dsd-neo/bin/dsd-neo.exe", mode, "-i", "-", "-s", "48000", "-o", "-"],
            input=pcm.tobytes(), capture_output=True,
        )
        lines = [re.sub(r"\x1b\[[0-9;]*m", "", l) for l in p.stderr.decode(errors="replace").splitlines()]
        syncs = sum(1 for l in lines if "Sync:" in l and "no sync" not in l)
        clip = next((l.split("CLIP")[1].split(":")[0].strip() for l in lines if "CLIP" in l), "-")
        hdr = next((l.split(":")[-1].strip() for l in lines if "Total header errors" in l), "?")
        ids = {m for l in lines for m in re.findall(r"(?:TGT=\d+ SRC=\d+|Group \d+ Source \d+)", l)}
        print(f"squelch={squelch!s:5} scale={scale:6}  sync={syncs:3}  audio={len(p.stdout)/4/8000:5.2f}s  clip={clip:6}  hdr_err={hdr:4}  ids={sorted(ids)[:4]}")
