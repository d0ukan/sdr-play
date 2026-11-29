// 256-entry waterfall palette (black -> blue -> cyan -> yellow -> red -> white), packed as RGBA.
const STOPS: [number, number, number, number][] = [
  [0.0, 0, 0, 0],
  [0.15, 0, 0, 90],
  [0.35, 0, 110, 200],
  [0.55, 0, 220, 200],
  [0.7, 240, 230, 0],
  [0.85, 255, 70, 0],
  [1.0, 255, 255, 255],
];

function build(): Uint32Array {
  const lut = new Uint32Array(256);
  for (let i = 0; i < 256; i++) {
    const t = i / 255;
    let k = 0;
    while (k < STOPS.length - 2 && t > STOPS[k + 1][0]) k++;
    const [t0, r0, g0, b0] = STOPS[k];
    const [t1, r1, g1, b1] = STOPS[k + 1];
    const f = (t - t0) / (t1 - t0);
    const r = Math.round(r0 + (r1 - r0) * f);
    const g = Math.round(g0 + (g1 - g0) * f);
    const b = Math.round(b0 + (b1 - b0) * f);
    lut[i] = (255 << 24) | (b << 16) | (g << 8) | r; // little-endian RGBA in ImageData
  }
  return lut;
}

export const COLORMAP = build();
