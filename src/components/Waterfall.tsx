import { useEffect, useRef } from "react";
import { COLORMAP } from "../lib/colormap";
import { frameBus } from "../lib/frameBus";
import { freqAt } from "../lib/format";
import { panBy, resetView, subscribeView, toSpan } from "../lib/view";

interface Props {
  dbMin: number;
  dbMax: number;
  onTune: (hz: number) => void;
}

const DRAG_PX = 4;

/** Scrolling waterfall: one row per frame, newest on top. Canvas width = FFT size. */
export function Waterfall({ dbMin, dbMax, onTune }: Props) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const range = useRef({ dbMin, dbMax });
  range.current = { dbMin, dbMax };
  const drag = useRef<{ x: number; moved: boolean } | null>(null);

  useEffect(() => {
    const canvas = canvasRef.current!;
    const ctx = canvas.getContext("2d", { willReadFrequently: false })!;
    let row: ImageData | null = null;

    const fitHeight = () => {
      const h = Math.max(1, Math.floor(canvas.clientHeight));
      if (canvas.height !== h) canvas.height = h; // resizing clears the canvas
    };
    const ro = new ResizeObserver(fitHeight);
    ro.observe(canvas);
    fitHeight();

    // Old rows were drawn for another window: start fresh when the view changes.
    const unsubView = subscribeView(() => ctx.clearRect(0, 0, canvas.width, canvas.height));

    const unsub = frameBus.subscribe(({ bins }) => {
      const n = bins.length;
      if (canvas.width !== n) {
        canvas.width = n;
        row = null;
      }
      if (!row) row = ctx.createImageData(n, 1);
      const px = new Uint32Array(row.data.buffer);
      const { dbMin, dbMax } = range.current;
      const k = 255 / (dbMax - dbMin);
      // Resample the visible window onto the full row width (max per column).
      for (let i = 0; i < n; i++) {
        const a = Math.min(n - 1, Math.max(0, Math.floor(toSpan(i / n) * n)));
        const b = Math.max(a + 1, Math.floor(toSpan((i + 1) / n) * n));
        let m = -Infinity;
        for (let j = a; j < b && j < n; j++) if (bins[j] > m) m = bins[j];
        const v = (m - dbMin) * k;
        px[i] = COLORMAP[v <= 0 ? 0 : v >= 255 ? 255 : v | 0];
      }
      const H = canvas.height;
      if (H > 1) ctx.drawImage(canvas, 0, 0, n, H - 1, 0, 1, n, H - 1);
      ctx.putImageData(row, 0, 0);
    });

    return () => {
      ro.disconnect();
      unsub();
      unsubView();
    };
  }, []);

  return (
    <div className="pane waterfall">
      <canvas
        ref={canvasRef}
        onMouseDown={(e) => {
          if (e.button === 0) drag.current = { x: e.clientX, moved: false };
        }}
        onMouseMove={(e) => {
          const d = drag.current;
          if (!d) return;
          const dx = e.clientX - d.x;
          if (!d.moved && Math.abs(dx) < DRAG_PX) return;
          d.moved = true;
          d.x = e.clientX;
          panBy(dx / e.currentTarget.getBoundingClientRect().width);
        }}
        onMouseUp={() => setTimeout(() => (drag.current = null), 0)}
        onMouseLeave={() => (drag.current = null)}
        onClick={(e) => {
          if (drag.current?.moved) return;
          const f = frameBus.latest;
          if (!f) return;
          const r = e.currentTarget.getBoundingClientRect();
          onTune(freqAt(toSpan((e.clientX - r.left) / r.width), f.centerHz, f.sampleRate));
        }}
        onDoubleClick={resetView}
      />
    </div>
  );
}
