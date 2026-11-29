"""Reference NFM discriminator (ideal FFT filter) -> dsd-neo, to compare against the
app's Rust demodulator on the same recording.
Usage: python scripts/disc_to_dsd.py <seg.iq> <vfo_offset_hz> <dsd args...>
"""
import subprocess
import sys

import numpy as np
from numpy.fft import fft, fftfreq, ifft

path, offset = sys.argv[1], float(sys.argv[2])
dsd_args = sys.argv[3:]
fs = 2_400_000
raw = np.fromfile(path, dtype=np.uint8).astype(np.float32) - 127.5
iq = (raw[0::2] + 1j * raw[1::2]) / 127.5
t = np.arange(len(iq)) / fs
iq = iq * np.exp(-2j * np.pi * offset * t)
X = fft(iq)
X[np.abs(fftfreq(len(iq), 1 / fs)) > 6500] = 0
y = ifft(X)[::50]
d = np.angle(y[1:] * np.conj(y[:-1])) * 48000 / (2 * np.pi)  # Hz
d -= np.median(d)
pcm = np.clip(d / 5000 * 26000, -32768, 32767).astype("<i2")
p = subprocess.run(
    ["tools/dsd-neo/bin/dsd-neo.exe", *dsd_args, "-i", "-", "-s", "48000", "-o", "null"],
    input=pcm.tobytes(), capture_output=True,
)
lines = p.stderr.decode(errors="replace").splitlines()
syncs = [l for l in lines if "Sync:" in l and "no sync" not in l]
print(f"sync lines: {len(syncs)}")
for l in syncs[:6]:
    print("  |", l.strip()[:110])
for l in lines:
    if "Group" in l or "TGT=" in l:
        print("  >", l.strip()[:110])
