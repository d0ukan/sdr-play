import { useEffect, useState } from "react";
import type { Mode } from "../lib/ipc";
import { formatMHz } from "../lib/format";
import { MODES } from "../lib/modes";

export const SQUELCH_OFF = -80;

interface Props {
  running: boolean;
  canStart: boolean;
  onStart: () => void;
  onStop: () => void;
  vfoHz: number;
  step: number;
  onTune: (hz: number) => void;
  mode: Mode;
  /** Digital mode with analog FM on also needs the squelch. */
  showSquelch: boolean;
  onMode: (m: Mode) => void;
  volume: number;
  onVolume: (v: number) => void;
  squelch: number | null;
  onSquelch: (s: number | null) => void;
  settingsOpen: boolean;
  onToggleSettings: () => void;
  logOpen: boolean;
  onToggleLog: () => void;
  aprsOpen: boolean;
  onToggleAprs: () => void;
}

export function TopBar(p: Props) {
  const [text, setText] = useState(formatMHz(p.vfoHz, 5));
  const [editing, setEditing] = useState(false);
  useEffect(() => {
    if (!editing) setText(formatMHz(p.vfoHz, 5));
  }, [p.vfoHz, editing]);

  const commit = () => {
    const mhz = parseFloat(text.replace(",", "."));
    if (Number.isFinite(mhz) && mhz > 0) p.onTune(mhz * 1e6);
    setEditing(false);
  };

  return (
    <div className="topbar">
      {p.running ? (
        <button className="btn stop" onClick={p.onStop}>■ Durdur</button>
      ) : (
        <button className="btn start" onClick={p.onStart} disabled={!p.canStart} title={p.canStart ? "" : "SDR bulunamadı"}>
          ▶ Başlat
        </button>
      )}

      <div className="freq">
        <button className="icon" onClick={() => p.onTune(p.vfoHz - p.step)} title="Aşağı">◀</button>
        <input
          className="freq-input"
          value={text}
          spellCheck={false}
          onFocus={(e) => {
            setEditing(true);
            e.target.select();
          }}
          onChange={(e) => setText(e.target.value)}
          onBlur={commit}
          onKeyDown={(e) => {
            if (e.key === "Enter") (e.target as HTMLInputElement).blur();
            if (e.key === "Escape") {
              setEditing(false);
              (e.target as HTMLInputElement).blur();
            }
          }}
          onWheel={(e) => p.onTune(p.vfoHz + (e.deltaY < 0 ? p.step : -p.step))}
          title="Frekansı yaz ve Enter'a bas, ya da fare tekerleğini kullan"
        />
        <span className="unit">MHz</span>
        <button className="icon" onClick={() => p.onTune(p.vfoHz + p.step)} title="Yukarı">▶</button>
      </div>

      <div className="chips">
        {MODES.map((m) => (
          <button
            key={m.id}
            className={m.id === p.mode ? "chip active" : "chip"}
            title={m.title}
            onClick={() => p.onMode(m.id)}
          >
            {m.label}
          </button>
        ))}
      </div>

      <div className="sliders">
        <label title="Ses seviyesi">
          <span>Ses</span>
          <input
            type="range"
            min={0}
            max={100}
            step={1}
            value={Math.round(p.volume * 100)}
            onChange={(e) => p.onVolume(Number(e.target.value) / 100)}
          />
        </label>
        {p.showSquelch && (
        <label title="Bu seviyenin altındaki sinyallerde ses kapanır (parazit kesici)">
          <span>Squelch</span>
          <input
            type="range"
            min={SQUELCH_OFF}
            max={0}
            step={1}
            value={p.squelch ?? SQUELCH_OFF}
            onChange={(e) => {
              const v = Number(e.target.value);
              p.onSquelch(v <= SQUELCH_OFF ? null : v);
            }}
          />
          <em>{p.squelch === null ? "kapalı" : `${p.squelch} dB`}</em>
        </label>
        )}
      </div>

      <button
        className={p.logOpen ? "btn log-btn active" : "btn log-btn"}
        onClick={p.onToggleLog}
        title="Kaydedilen çağrılar: ara, filtrele, CSV'ye aktar"
      >
        Log
      </button>
      <button
        className={p.aprsOpen ? "btn aprs-btn active" : "btn aprs-btn"}
        onClick={p.onToggleAprs}
        title="APRS paketleri: istasyonlar, konumlar, mesajlar"
      >
        APRS
      </button>
      <button
        className={p.settingsOpen ? "icon gear active" : "icon gear"}
        onClick={p.onToggleSettings}
        title="Ayarlar"
      >
        ⚙
      </button>
    </div>
  );
}
