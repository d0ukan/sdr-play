import type { DeviceInfo, Protocol, Undecoded } from "../lib/ipc";
import { ProtocolChips } from "./ProtocolChips";

const STEPS = [1e3, 5e3, 6.25e3, 10e3, 12.5e3, 25e3, 100e3, 1e6];
const FFT_SIZES = [1024, 2048, 4096, 8192, 16384];

export type SettingsSection = "device" | "display" | "digital" | "scan" | "aprs" | "log" | "about";

const SECTIONS: { id: SettingsSection; label: string }[] = [
  { id: "device", label: "Cihaz" },
  { id: "display", label: "Görünüm" },
  { id: "digital", label: "Dijital" },
  { id: "scan", label: "Tarama" },
  { id: "aprs", label: "APRS" },
  { id: "log", label: "Kayıtlar" },
  { id: "about", label: "Kısayollar ve hakkında" },
];

const SHORTCUTS: [string, string][] = [
  ["F5", "Başlat / durdur"],
  ["F6", "Taramayı başlat / durdur"],
  ["F7", "Taramada bu frekansı atla"],
  ["Ctrl + 1 … 4", "Mod: Dijital, FM, AM, Radyo"],
  ["Ctrl + L", "Çağrı kaydı"],
  ["Ctrl + P", "APRS paketleri"],
  ["Ctrl + ,", "Ayarlar"],
  ["Ctrl + E", "Çağrı kaydını CSV'ye aktar"],
  ["Ctrl + tekerlek", "Spektrumu yakınlaştır"],
  ["Sürükle / çift tık", "Spektrumu kaydır / sıfırla"],
  ["Tekerlek", "Frekansı adım adım değiştir"],
  ["Esc", "Açık ekranı kapat"],
];

interface Props {
  section: SettingsSection;
  onSection: (s: SettingsSection) => void;
  onClose: () => void;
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
  autoLevel: boolean;
  onAutoLevelMode: (on: boolean) => void;
  protocols: Protocol[];
  onProtocols: (p: Protocol[]) => void;
  scanThreshold: number;
  onScanThreshold: (db: number) => void;
  undecoded: Undecoded;
  onUndecoded: (u: Undecoded) => void;
  skipCarriers: boolean;
  onSkipCarriers: (v: boolean) => void;
  onOpenLogDir: () => void;
  aprsOn: boolean;
  onAprsOn: (on: boolean) => void;
  aprsFreqHz: number;
  onAprsFreq: (hz: number) => void;
  onTuneAprs: () => void;
  onOpenRecDir: () => void;
}

/** Full-screen settings, split into sections. Defaults work without touching anything here. */
export function SettingsPanel(p: Props) {
  return (
    <div className="settings-view">
      <nav className="settings-nav">
        <div className="settings-title">Ayarlar</div>
        {SECTIONS.map((s) => (
          <button
            key={s.id}
            className={p.section === s.id ? "nav-item active" : "nav-item"}
            onClick={() => p.onSection(s.id)}
          >
            {s.label}
          </button>
        ))}
      </nav>
      <div className="settings-body">
        <button className="icon settings-close" onClick={p.onClose} title="Kapat (Esc)">✕</button>
        {p.section === "device" && <DeviceSection {...p} />}
        {p.section === "display" && <DisplaySection {...p} />}
        {p.section === "digital" && (
          <Section title="Dijital" hint="Sağ paneldeki düğmelerle aynı seçim. Taramada da geçerli.">
            <Row label="Çözülecek protokoller">
              <ProtocolChips value={p.protocols} onChange={p.onProtocols} />
            </Row>
            <p className="hint">
              FM veya AM açıksa, dijital çağrı yokken analog yayın da duyulur (squelch üst çubukta; ikisi birden açıksa FM). TETRA ve trunk takibi henüz yok.
            </p>
          </Section>
        )}
        {p.section === "scan" && (
          <Section title="Tarama" hint="Değişiklikler sonraki taramada geçerli; eşik hemen uygulanır.">
            <Row label="Eşik">
              <input
                type="range"
                min={4}
                max={30}
                step={1}
                value={p.scanThreshold}
                onChange={(e) => p.onScanThreshold(Number(e.target.value))}
              />
              <span className="mono">+{p.scanThreshold} dB</span>
              <small>gürültünün üstü; çöplere takılıyorsa artır</small>
            </Row>
            <Row label="Çözülemeyen sinyal">
              <select value={p.undecoded} onChange={(e) => p.onUndecoded(e.target.value as Undecoded)}>
                <option value="skip">5 dk atla</option>
                <option value="session">Bu tarama boyunca atla</option>
                <option value="lock">Kalıcı kilitle</option>
              </select>
              <small>Dijital modda 4 sn içinde çözülemezse</small>
            </Row>
            <Row label="Taşıyıcıları geç">
              <input type="checkbox" checked={p.skipCarriers} onChange={(e) => p.onSkipCarriers(e.target.checked)} />
              <small>Dijitalde modülasyonsuz parazitleri yok say</small>
            </Row>
          </Section>
        )}
        {p.section === "aprs" && (
          <Section title="APRS" hint="1200 baud paket radyo: istasyon konumları, mesajlar, hava durumu.">
            <Row label="APRS çöz">
              <input type="checkbox" checked={p.aprsOn} onChange={(e) => p.onAprsOn(e.target.checked)} />
              <small>FM modundaki her frekansta paketleri çöz ve kaydet</small>
            </Row>
            <Row label="APRS frekansı">
              <input
                type="number"
                step={0.0125}
                value={p.aprsFreqHz / 1e6}
                onChange={(e) => {
                  const v = Number(e.target.value);
                  if (v >= 24 && v <= 1766) p.onAprsFreq(Math.round(v * 1e6));
                }}
              />
              <span className="muted">MHz</span>
              <button className="btn" onClick={p.onTuneAprs}>Şimdi git</button>
              <small>Türkiye/Avrupa: 144.800 · ABD: 144.390</small>
            </Row>
          </Section>
        )}
        {p.section === "log" && (
          <Section title="Kayıtlar">
            <Row label="Çağrı kaydı">
              <button className="btn" onClick={p.onOpenLogDir}>Klasörü aç</button>
              <small>logs/calls.db · CSV dosyaları da buraya yazılır</small>
            </Row>
            <Row label="Ham sinyal (IQ)">
              <button className="btn" onClick={p.onOpenRecDir}>Klasörü aç</button>
              <small>recordings/ · alt çubuktaki ● Kaydet ile</small>
            </Row>
          </Section>
        )}
        {p.section === "about" && (
          <Section title="Kısayollar">
            <table className="shortcuts">
              <tbody>
                {SHORTCUTS.map(([k, v]) => (
                  <tr key={k}>
                    <td className="mono">{k}</td>
                    <td>{v}</td>
                  </tr>
                ))}
              </tbody>
            </table>
            <p className="hint">sdr-play · RTL-SDR alıcı ve dijital ses çözücü (dsd-neo).</p>
          </Section>
        )}
      </div>
    </div>
  );
}

function DeviceSection(p: Props) {
  return (
    <Section title="Cihaz">
      <Row label="SDR">
        <select value={p.deviceIndex} disabled={p.running} onChange={(e) => p.onDeviceIndex(Number(e.target.value))}>
          {p.devices.length === 0 && <option value={0}>Bulunamadı</option>}
          {p.devices.map((d) => (
            <option key={d.index} value={d.index}>
              {d.product || d.name} {d.serial && `(${d.serial})`}
            </option>
          ))}
        </select>
        {p.running && <small>Değiştirmek için önce durdur</small>}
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
    </Section>
  );
}

function DisplaySection(p: Props) {
  return (
    <Section title="Görünüm">
      <Row label="Ayar adımı">
        <select value={p.step} onChange={(e) => p.onStep(Number(e.target.value))}>
          {STEPS.map((s) => (
            <option key={s} value={s}>{s >= 1e6 ? `${s / 1e6} MHz` : `${s / 1e3} kHz`}</option>
          ))}
        </select>
        <small>tekerlek ve oklarla frekans değişimi</small>
      </Row>
      <Row label="Spektrum çözünürlüğü">
        <select value={p.fftSize} onChange={(e) => p.onFftSize(Number(e.target.value))}>
          {FFT_SIZES.map((n) => (
            <option key={n} value={n}>{n}</option>
          ))}
        </select>
        <small>yakınlaştırınca yüksek değer daha net</small>
      </Row>
      <Row label="Renk aralığı">
        <label className="inline-check">
          <input type="checkbox" checked={p.autoLevel} onChange={(e) => p.onAutoLevelMode(e.target.checked)} />
          Otomatik
        </label>
        <input type="number" step={5} value={p.dbMin} disabled={p.autoLevel} onChange={(e) => p.onDbRange(Number(e.target.value), p.dbMax)} />
        <span>…</span>
        <input type="number" step={5} value={p.dbMax} disabled={p.autoLevel} onChange={(e) => p.onDbRange(p.dbMin, Number(e.target.value))} />
        {!p.autoLevel && <button className="btn" onClick={p.onAutoLevel}>Bir kez ayarla</button>}
        <small>{p.autoLevel ? "gürültü ve kazanç değiştikçe kendiliğinden" : "elle"}</small>
      </Row>
    </Section>
  );
}

function Section({ title, hint, children }: { title: string; hint?: string; children: React.ReactNode }) {
  return (
    <section className="settings-section">
      <h2>{title}</h2>
      {hint && <p className="hint section-hint">{hint}</p>}
      {children}
    </section>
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
