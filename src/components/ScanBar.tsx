import { BANDS } from "../lib/bands";
import { formatMHz } from "../lib/format";

export type ScanState = "off" | "sweeping" | "holding";

interface Props {
  running: boolean;
  bandId: string;
  onBand: (id: string) => void;
  state: ScanState;
  freqHz: number;
  sweepMs: number | null;
  onStart: () => void;
  onStop: () => void;
  onSkip: () => void;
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
      </select>
      {active ? (
        <button className="btn stop" onClick={p.onStop}>■ Taramayı durdur</button>
      ) : (
        <button className="btn" onClick={p.onStart} disabled={!p.running} title={p.running ? "" : "Önce Başlat'a bas"}>
          ▶ Taramayı başlat
        </button>
      )}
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
