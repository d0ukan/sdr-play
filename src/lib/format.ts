export const formatMHz = (hz: number, digits = 4) => (hz / 1e6).toFixed(digits);

/** Frequency at horizontal position `x` (0..1) of a frame-spanning view. */
export const freqAt = (x: number, centerHz: number, sampleRate: number) =>
  centerHz - sampleRate / 2 + x * sampleRate;
