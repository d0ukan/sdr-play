"""Finds transmissions in a raw u8 I/Q recording (2.4 MS/s) and classifies them as
TDMA (DMR) or continuous (P25 etc.). Optionally writes the 48 kHz discriminator WAV
the app would feed to the decoder.
Usage: python scripts/find_tx.py <file.iq> <vfo_offset_hz> [out_disc.wav]
"""
import sys
import wave

import numpy as np
from numpy.fft import fft, fftfreq, ifft

path, off = sys.argv[1], float(sys.argv[2])
out_wav = sys.argv[3] if len(sys.argv) > 3 else None
fs = 2_400_000
raw = np.memmap(path, dtype=np.uint8, mode="r")
n = len(raw) // 2
step = 24_000  # 10 ms
env, disc = [], []
phase = 0.0
for k in range(0, n - step, step):
    b = raw[2 * k:2 * (k + step)].astype(np.float32) - 127.5
    iq = (b[0::2] + 1j * b[1::2]) / 127.5
    t = (np.arange(step) + k) / fs
    y = iq * np.exp(-2j * np.pi * off * t)
    X = fft(y)
    X[np.abs(fftfreq(step, 1 / fs)) > 6500] = 0
    z = ifft(X)
    env.append(10 * np.log10(np.mean(np.abs(z) ** 2) + 1e-12))
    if out_wav:
        disc.append(z[::50])
env = np.array(env)
on = env > np.percentile(env, 5) + 15

starts = []
i = 0
while i < len(on):
    if on[i]:
        j = i
        while j < len(on) and on[j:j + 10].any():
            j += 1
        frac = on[i:j].mean()
        kind = "TDMA (DMR)" if frac < 0.85 else "continuous (P25)"
        print(f"tx {i / 100:6.2f}-{j / 100:6.2f}s  {kind}")
        starts.append(i / 100)
        i = j
    else:
        i += 1
print("STARTS", ",".join(f"{s:.2f}" for s in starts))

if out_wav:
    y = np.concatenate(disc)
    d = np.angle(y[1:] * np.conj(y[:-1])) * 48000 / (2 * np.pi)
    d -= np.median(d[np.repeat(on, 480)[:len(d)]])
    pcm = np.clip(d / 5000 * 26000, -32768, 32767).astype("<i2")
    w = wave.open(out_wav, "wb")
    w.setnchannels(1)
    w.setsampwidth(2)
    w.setframerate(48000)
    w.writeframes(pcm.tobytes())
    w.close()
    print("wrote", out_wav)
