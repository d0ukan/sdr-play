import type { DeviceInfo, Undecoded } from "../lib/ipc";

const STEPS = [1e3, 5e3, 6.25e3, 10e3, 12.5e3, 25e3, 100e3, 1e6];
const FFT_SIZES = [1024, 2048, 4096, 8192];

interface Props {
  devices: DeviceInfo[];
  deviceIndex: number;
  onDeviceIndex: (i: number) => void;
  running: boolean;
  step: number;
  onStep: (s: number) => void;
  gains: number[];
  gain: number | null;
  onGain: (g: number | null) => void;
  ppm: number;
  onPpm: (p: number) => void;
  fftSize: number;
  onFftSize: (n: number) => void;
  dbMin: number;
  dbMax: number;
  onDbRange: (min: number, max: number) => void;
  onAutoLevel: () => void;
  scanThreshold: number;
  onScanThreshold: (db: number) => void;
  undecoded: Undecoded;
  onUndecoded: (u: Undecoded) => void;
  skipCarriers: boolean;
  onSkipCarriers: (v: boolean) => void;
}

/** Advanced settings, hidden behind the gear button. Defaults work without touching these. */
export function SettingsPanel(p: Props) {
  return (
    <div className="settings">
      <Row label="Cihaz">
        <select value={p.deviceIndex} disabled={p.running} onChange={(e) => p.onDeviceIndex(Number(e.target.value))}>
          {p.devices.length === 0 && <option value={0}>Bulunamadı</option>}
          {p.devices.map((d) => (
            <option key={d.index} value={d.index}>
              {d.product || d.name} {d.serial && `(${d.serial})`}
            </option>
          ))}
        </select>
      </Row>
      <Row label="Adım">
        <select value={p.step} onChange={(e) => p.onStep(Number(e.target.value))}>
          {STEPS.map((s) => (
            <option key={s} value={s}>{s >= 1e6 ? `${s / 1e6} MHz` : `${s / 1e3} kHz`}</option>
          ))}
        </select>
      </Row>
      <Row label="Kazanç (gain)">
        <select value={p.gain ?? "auto"} onChange={(e) => p.onGain(e.target.value === "auto" ? null : Number(e.target.value))}>
          <option value="auto">Otomatik</option>
          {p.gains.map((g) => (
            <option key={g} value={g}>{(g / 10).toFixed(1)} dB</option>
          ))}
        </select>
        {p.gains.length === 0 && <small>Başlatınca seçenekler gelir</small>}
      </Row>
      <Row label="Frekans düzeltme">
        <input type="number" value={p.ppm} onChange={(e) => p.onPpm(Number(e.target.value) || 0)} />
        <small>ppm (V4 için 0)</small>
      </Row>
      <Row label="Spektrum çözünürlüğü">
        <select value={p.fftSize} onChange={(e) => p.onFftSize(Number(e.target.value))}>
          {FFT_SIZES.map((n) => (
            <option key={n} value={n}>{n}</option>
          ))}
        </select>
      </Row>
      <Row label="Renk aralığı">
        <input type="number" step={5} value={p.dbMin} onChange={(e) => p.onDbRange(Number(e.target.value), p.dbMax)} />
        <span>…</span>
        <input type="number" step={5} value={p.dbMax} onChange={(e) => p.onDbRange(p.dbMin, Number(e.target.value))} />
        <button className="btn" onClick={p.onAutoLevel}>Otomatik</button>
      </Row>

      <div className="settings-head">Tarama <small>(sonraki taramada geçerli)</small></div>
      <Row label="Hassasiyet">
        <input
          type="number"
          min={4}
          max={30}
          value={p.scanThreshold}
          onChange={(e) => p.onScanThreshold(Math.min(30, Math.max(4, Number(e.target.value) || 10)))}
        />
        <small>dB gürültü üstü (düşük = daha çok sinyal)</small>
      </Row>
      <Row label="Çözülemeyen sinyal">
        <select value={p.undecoded} onChange={(e) => p.onUndecoded(e.target.value as Undecoded)}>
          <option value="skip">5 dk atla</option>
          <option value="session">Bu tarama boyunca atla</option>
          <option value="lock">Kalıcı kilitle</option>
        </select>
        <small>Dijital</small>
      </Row>
      <Row label="Taşıyıcıları geç">
        <input type="checkbox" checked={p.skipCarriers} onChange={(e) => p.onSkipCarriers(e.target.checked)} />
        <small>Dijitalde modülasyonsuz parazitleri yok say</small>
      </Row>
    </div>
  );
}

function Row({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="row">
      <span className="row-label">{label}</span>
      <div className="row-body">{children}</div>
    </div>
  );
}
