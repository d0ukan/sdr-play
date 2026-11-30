import { useEffect, useRef, useState } from "react";
import { frameBus } from "../lib/frameBus";
import { formatMHz, freqAt } from "../lib/format";
import { panBy, resetView, subscribeView, toScreen, toSpan, view, zoomAt } from "../lib/view";

interface Props {
  dbMin: number;
  dbMax: number;
  /** Width of the listened channel, drawn as a band around the VFO. */
  channelBw: number;
  onTune: (hz: number) => void;
  /** Mouse wheel: +1 / -1 step. */
  onStepTune: (dir: 1 | -1) => void;
  /** Hide the VFO marker (while the scanner sweeps, it means nothing). */
  hideVfo?: boolean;
}

const NICE_STEPS = [1e3, 2e3, 5e3, 10e3, 12.5e3, 25e3, 50e3, 100e3, 200e3, 250e3, 500e3, 1e6, 2e6, 5e6];
/** Mouse movement (px) that turns a click into a drag. */
const DRAG_PX = 4;

export function Spectrum({ dbMin, dbMax, channelBw, onTune, onStepTune, hideVfo = false }: Props) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const hoverX = useRef<number | null>(null);
  const range = useRef({ dbMin, dbMax, channelBw, hideVfo });
  range.current = { dbMin, dbMax, channelBw, hideVfo };
  const stepRef = useRef(onStepTune);
  stepRef.current = onStepTune;
  const drag = useRef<{ x: number; moved: boolean } | null>(null);
  const [zoom, setZoom] = useState(view.zoom);

  useEffect(() => subscribeView(() => setZoom(view.zoom)), []);

  useEffect(() => {
    const canvas = canvasRef.current!;
    const ctx = canvas.getContext("2d")!;
    let dirty = true;
    let raf = 0;

    const resize = () => {
      const dpr = window.devicePixelRatio || 1;
      canvas.width = Math.max(1, Math.floor(canvas.clientWidth * dpr));
      canvas.height = Math.max(1, Math.floor(canvas.clientHeight * dpr));
      dirty = true;
    };
    const ro = new ResizeObserver(resize);
    ro.observe(canvas);
    resize();

    const unsub = frameBus.subscribe(() => (dirty = true));
    const unsubView = subscribeView(() => (dirty = true));

    // Native listener: Ctrl+wheel must not zoom the whole page, which needs a non-passive handler.
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const r = canvas.getBoundingClientRect();
      if (e.ctrlKey) zoomAt((e.clientX - r.left) / r.width, e.deltaY < 0 ? 1.5 : 1 / 1.5);
      else stepRef.current(e.deltaY < 0 ? 1 : -1);
    };
    canvas.addEventListener("wheel", onWheel, { passive: false });

    const draw = () => {
      raf = requestAnimationFrame(draw);
      if (!dirty) return;
      dirty = false;
      const dpr = window.devicePixelRatio || 1;
      const W = canvas.width;
      const H = canvas.height;
      const { dbMin, dbMax } = range.current;
      const yOf = (db: number) => H - ((db - dbMin) / (dbMax - dbMin)) * H;

      ctx.fillStyle = "#0b1020";
      ctx.fillRect(0, 0, W, H);
      ctx.font = `${11 * dpr}px ui-monospace, monospace`;
      ctx.lineWidth = 1;

      // dB grid
      ctx.strokeStyle = "#1e293b";
      ctx.fillStyle = "#64748b";
      for (let db = Math.ceil(dbMin / 10) * 10; db <= dbMax; db += 10) {
        const y = Math.round(yOf(db)) + 0.5;
        ctx.beginPath();
        ctx.moveTo(0, y);
        ctx.lineTo(W, y);
        ctx.stroke();
        ctx.fillText(`${db}`, 4 * dpr, y - 3 * dpr);
      }

      const f = frameBus.latest;
      if (!f) return;
      const { centerHz, sampleRate, bins } = f;
      const span = sampleRate / view.zoom;
      const lo = freqAt(toSpan(0), centerHz, sampleRate);

      // Frequency grid over the visible window
      const step = NICE_STEPS.find((s) => (span / s) * (90 * dpr) <= W) ?? 10e6;
      for (let hz = Math.ceil(lo / step) * step; hz <= lo + span; hz += step) {
        const x = Math.round(((hz - lo) / span) * W) + 0.5;
        ctx.strokeStyle = "#1e293b";
        ctx.beginPath();
        ctx.moveTo(x, 0);
        ctx.lineTo(x, H);
        ctx.stroke();
        ctx.fillStyle = "#64748b";
        ctx.fillText(formatMHz(hz, step < 10e3 ? 4 : 3), x + 3 * dpr, H - 4 * dpr);
      }

      // Trace: max of bins per pixel column so narrow carriers stay visible.
      const n = bins.length;
      ctx.beginPath();
      for (let x = 0; x < W; x++) {
        const a = Math.min(n - 1, Math.max(0, Math.floor(toSpan(x / W) * n)));
        const b = Math.max(a + 1, Math.floor(toSpan((x + 1) / W) * n));
        let m = -Infinity;
        for (let i = a; i < b && i < n; i++) if (bins[i] > m) m = bins[i];
        const y = yOf(m);
        if (x === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
      ctx.strokeStyle = "#22d3ee";
      ctx.lineWidth = 1.2 * dpr;
      ctx.stroke();
      ctx.lineTo(W, H);
      ctx.lineTo(0, H);
      ctx.closePath();
      ctx.fillStyle = "rgba(34, 211, 238, 0.12)";
      ctx.fill();

      // VFO: shaded channel band + line at the listening frequency.
      if (!range.current.hideVfo) {
        const vx = toScreen(0.5 + f.vfoOffsetHz / sampleRate) * W;
        const bw = Math.max(2 * dpr, (range.current.channelBw / span) * W);
        ctx.fillStyle = "rgba(244, 63, 94, 0.15)";
        ctx.fillRect(vx - bw / 2, 0, bw, H);
        ctx.strokeStyle = "#f43f5e";
        ctx.lineWidth = 1;
        ctx.beginPath();
        ctx.moveTo(Math.round(vx) + 0.5, 0);
        ctx.lineTo(Math.round(vx) + 0.5, H);
        ctx.stroke();
      }

      // Hover cursor
      if (hoverX.current !== null) {
        const x = hoverX.current * W;
        ctx.strokeStyle = "#e2e8f0";
        ctx.setLineDash([4 * dpr, 4 * dpr]);
        ctx.beginPath();
        ctx.moveTo(x, 0);
        ctx.lineTo(x, H);
        ctx.stroke();
        ctx.setLineDash([]);
        const label = `${formatMHz(freqAt(toSpan(hoverX.current), centerHz, sampleRate))} MHz`;
        const tw = ctx.measureText(label).width;
        const lx = Math.min(x + 6 * dpr, W - tw - 6 * dpr);
        ctx.fillStyle = "#e2e8f0";
        ctx.fillText(label, lx, 14 * dpr);
      }
    };
    raf = requestAnimationFrame(draw);

    return () => {
      cancelAnimationFrame(raf);
      ro.disconnect();
      unsub();
      unsubView();
      canvas.removeEventListener("wheel", onWheel);
    };
  }, []);

  const relX = (e: React.MouseEvent) => {
    const r = e.currentTarget.getBoundingClientRect();
    return (e.clientX - r.left) / r.width;
  };

  return (
    <div className="pane spectrum">
      <canvas
        ref={canvasRef}
        className={drag.current?.moved ? "dragging" : undefined}
        onMouseDown={(e) => {
          if (e.button === 0) drag.current = { x: e.clientX, moved: false };
        }}
        onMouseMove={(e) => {
          hoverX.current = relX(e);
          const d = drag.current;
          if (!d) return;
          const dx = e.clientX - d.x;
          if (!d.moved && Math.abs(dx) < DRAG_PX) return;
          d.moved = true;
          d.x = e.clientX;
          panBy(dx / e.currentTarget.getBoundingClientRect().width);
        }}
        onMouseUp={() => {
          // Let the click handler see whether this was a drag, then forget it.
          setTimeout(() => (drag.current = null), 0);
        }}
        onMouseLeave={() => {
          hoverX.current = null;
          drag.current = null;
        }}
        onClick={(e) => {
          if (drag.current?.moved) return;
          const f = frameBus.latest;
          if (f) onTune(freqAt(toSpan(relX(e)), f.centerHz, f.sampleRate));
        }}
        onDoubleClick={resetView}
      />
      <div className="zoom-ctl" title="Ctrl + tekerlek: yakınlaştır · sürükle: kaydır · çift tık: sıfırla">
        <button className="icon" onClick={() => zoomAt(0.5, 1 / 2)} disabled={zoom <= 1}>−</button>
        <button className="icon zoom-level" onClick={resetView} disabled={zoom <= 1}>
          {zoom < 10 ? zoom.toFixed(1) : zoom.toFixed(0)}×
        </button>
        <button className="icon" onClick={() => zoomAt(0.5, 2)} disabled={zoom >= 64}>+</button>
      </div>
    </div>
  );
}
