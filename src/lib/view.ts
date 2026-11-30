/**
 * Shared zoom/pan of the spectrum and waterfall. Positions are fractions of the
 * received span: 0 = lowest frequency of the frame, 1 = highest.
 */

const MAX_ZOOM = 64;

type Listener = () => void;
const listeners = new Set<Listener>();

export const view = {
  zoom: 1,
  /** Offset of the view centre from the span centre, as a fraction of the span. */
  pan: 0,
};

export function subscribeView(fn: Listener): () => void {
  listeners.add(fn);
  return () => listeners.delete(fn);
}

export function setView(zoom: number, pan: number) {
  const z = Math.min(MAX_ZOOM, Math.max(1, zoom));
  const half = 0.5 / z;
  const p = Math.min(0.5 - half, Math.max(-0.5 + half, pan));
  if (z === view.zoom && p === view.pan) return;
  view.zoom = z;
  view.pan = p;
  listeners.forEach((l) => l());
}

export const resetView = () => setView(1, 0);

/** Left edge of the visible window, as a span fraction. */
export const viewStart = () => 0.5 + view.pan - 0.5 / view.zoom;

/** Screen position (0..1) -> span fraction. */
export const toSpan = (x: number) => viewStart() + x / view.zoom;

/** Span fraction -> screen position (0..1). */
export const toScreen = (u: number) => (u - viewStart()) * view.zoom;

/** Zooms by `factor`, keeping the frequency under screen position `x` in place. */
export function zoomAt(x: number, factor: number) {
  const u = toSpan(x);
  const z = Math.min(MAX_ZOOM, Math.max(1, view.zoom * factor));
  setView(z, u - x / z + 0.5 / z - 0.5);
}

/** Moves the view by `dx` screen widths (positive = content moves right). */
export const panBy = (dx: number) => setView(view.zoom, view.pan - dx / view.zoom);
