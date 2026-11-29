"""Quick survey of a raw RTL-SDR u8 I/Q recording (2.4 MS/s): per-second strongest
carrier offset and power, so we know where and when transmissions happened.
Usage: python scripts/iq_survey.py <file.iq> [center_hz]
"""
import sys

import numpy as np

path = sys.argv[1]
center = float(sys.argv[2]) if len(sys.argv) > 2 else 0.0
fs = 2_400_000
n_fft = 8192
raw = np.memmap(path, dtype=np.uint8, mode="r")
secs = len(raw) // (2 * fs)
win = np.blackman(n_fft)
freqs = np.fft.fftshift(np.fft.fftfreq(n_fft, 1 / fs))
for s in range(secs):
    seg = raw[s * 2 * fs : (s + 1) * 2 * fs].astype(np.float32) - 127.5
    iq = (seg[0::2] + 1j * seg[1::2]) / 127.5
    acc = np.zeros(n_fft)
    for k in range(0, len(iq) - n_fft, n_fft * 4):
        acc += np.abs(np.fft.fft(iq[k : k + n_fft] * win)) ** 2
    spec = 10 * np.log10(np.fft.fftshift(acc) + 1e-12)
    spec[n_fft // 2 - 3 : n_fft // 2 + 4] = np.median(spec)  # ignore DC
    i = int(np.argmax(spec))
    floor = np.median(spec)
    print(f"t={s:2d}s  peak {spec[i]-floor:5.1f} dB over floor at offset {freqs[i]/1e3:8.2f} kHz"
          + (f"  ({(center + freqs[i]) / 1e6:.5f} MHz)" if center else "")
          + f"  iq rms {np.sqrt(np.mean(np.abs(iq)**2)):.3f}")
