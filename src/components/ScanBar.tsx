import { BANDS, CUSTOM_BAND, MAX_MHZ, MIN_MHZ } from "../lib/bands";
import { formatMHz } from "../lib/format";

export type ScanState = "off" | "sweeping" | "holding";

interface Props {
  running: boolean;
  bandId: string;
  onBand: (id: string) => void;
  customStart: number;
  customEnd: number;
  onCustom: (startMHz: number, endMHz: number) => void;
  state: ScanState;
  freqHz: number;
  sweepMs: number | null;
  onStart: () => void;
  onStop: () => void;
  onSkip: () => void;
  threshold: number;
  onThreshold: (db: number) => void;
}

/** Bottom bar: pick a band, start/stop scanning, see what the scanner is doing. */
export function ScanBar(p: Props) {
  const active = p.state !== "off";
  return (
    <div className="scanbar">
      <span className="scan-icon" aria-hidden>⌁</span>
      <select value={p.bandId} onChange={(e) => p.onBand(e.target.value)} disabled={active}>
        {BANDS.map((b) => (
          <option key={b.id} value={b.id}>{b.label}</option>
        ))}
        <option value={CUSTOM_BAND}>Özel aralık…</option>
      </select>
      {p.bandId === CUSTOM_BAND && (
        <span className="range">
          <input
            type="number"
            step={0.0125}
            min={MIN_MHZ}
            max={MAX_MHZ}
            value={p.customStart}
            disabled={active}
            onChange={(e) => p.onCustom(Number(e.target.value), p.customEnd)}
            title="Başlangıç (MHz)"
          />
          –
          <input
            type="number"
            step={0.0125}
            min={MIN_MHZ}
            max={MAX_MHZ}
            value={p.customEnd}
            disabled={active}
            onChange={(e) => p.onCustom(p.customStart, Number(e.target.value))}
            title="Bitiş (MHz)"
          />
          <span className="muted">MHz</span>
        </span>
      )}
      {active ? (
        <button className="btn stop" onClick={p.onStop}>■ Taramayı durdur</button>
      ) : (
        <button className="btn" onClick={p.onStart} disabled={!p.running} title={p.running ? "" : "Önce Başlat'a bas"}>
          ▶ Taramayı başlat
        </button>
      )}
      <label className="scan-thr" title="Taramanın duracağı en düşük sinyal (gürültünün kaç dB üstü). Çöplere takılıyorsa artır.">
        Eşik
        <input
          type="range"
          min={4}
          max={30}
          step={1}
          value={p.threshold}
          onChange={(e) => p.onThreshold(Number(e.target.value))}
        />
        <em>+{p.threshold} dB</em>
      </label>
      <span className="scan-status">
        {p.state === "off" && "Sinyal bulunca durur, dinler, bitince devam eder"}
        {p.state === "sweeping" && (
          <>
            Taranıyor… <span className="mono">{formatMHz(p.freqHz, 1)} MHz</span>
            {p.sweepMs !== null && <> · tam tur {(p.sweepMs / 1000).toFixed(1)} sn</>}
          </>
        )}
        {p.state === "holding" && (
          <>
            Dinleniyor <span className="mono hold">{formatMHz(p.freqHz, 4)} MHz</span>
          </>
        )}
      </span>
      {p.state === "holding" && (
        <button className="btn" onClick={p.onSkip} title="Bu frekansı 30 sn atla, taramaya devam et">
          Atla ⏭
        </button>
      )}
    </div>
  );
}
