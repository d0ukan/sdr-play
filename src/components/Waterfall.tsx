import { useEffect, useRef } from "react";
import { COLORMAP } from "../lib/colormap";
import { frameBus } from "../lib/frameBus";
import { freqAt } from "../lib/format";

interface Props {
  dbMin: number;
  dbMax: number;
  onTune: (hz: number) => void;
}

/** Scrolling waterfall: one row per frame, newest on top. Canvas width = FFT size. */
export function Waterfall({ dbMin, dbMax, onTune }: Props) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const range = useRef({ dbMin, dbMax });
  range.current = { dbMin, dbMax };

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
      for (let i = 0; i < n; i++) {
        const v = (bins[i] - dbMin) * k;
        px[i] = COLORMAP[v <= 0 ? 0 : v >= 255 ? 255 : v | 0];
      }
      const H = canvas.height;
      if (H > 1) ctx.drawImage(canvas, 0, 0, n, H - 1, 0, 1, n, H - 1);
      ctx.putImageData(row, 0, 0);
    });

    return () => {
      ro.disconnect();
      unsub();
    };
  }, []);

  return (
    <div className="pane waterfall">
    <canvas
      ref={canvasRef}
      onClick={(e) => {
        const f = frameBus.latest;
        if (!f) return;
        const r = e.currentTarget.getBoundingClientRect();
        onTune(freqAt((e.clientX - r.left) / r.width, f.centerHz, f.sampleRate));
      }}
    />
    </div>
  );
}
