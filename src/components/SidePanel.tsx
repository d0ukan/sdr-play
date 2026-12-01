import { useEffect, useState, type ReactNode } from "react";
import type { CallInfo, Mode, QualityInfo } from "../lib/ipc";
import { frameBus } from "../lib/frameBus";
import { formatMHz } from "../lib/format";
import { modeInfo } from "../lib/modes";
import { isAnalog, type Protocol, type SignalIdent } from "../lib/ipc";
import { ProtocolChips } from "./ProtocolChips";

const METER_MIN = -80;
const METER_MAX = 0;

export interface HistoryEntry extends CallInfo {
  time: string;
  freqHz: number;
}

/** A frequency the scanner found active. */
export interface FoundEntry {
  freqHz: number;
  maxDb: number;
  count: number;
  lastSeen: number;
  /** Set when a digital call was decoded there. */
  protocol?: string;
  /** The scanner held it in digital mode but nothing decoded. */
  undecoded?: boolean;
  /** An encrypted call was seen there. */
  encrypted?: boolean;
  /** Signal identification result while the scanner listened there. */
  guess?: string;
}

function ago(ms: number): string {
  const s = Math.max(0, Math.round((Date.now() - ms) / 1000));
  if (s < 60) return `${s} sn`;
  if (s < 3600) return `${Math.floor(s / 60)} dk`;
  return `${Math.floor(s / 3600)} sa`;
}

interface Props {
  running: boolean;
  vfoHz: number;
  mode: Mode;
  squelch: number | null;
  calls: CallInfo[];
  quality: QualityInfo | null;
  history: HistoryEntry[];
  found: FoundEntry[];
  lockouts: number[];
  onLockout: (hz: number) => void;
  onClearLockouts: () => void;
  onTune: (hz: number) => void;
  protocols: Protocol[];
  onProtocols: (p: Protocol[]) => void;
  ident: SignalIdent | null;
  /** Saved-channels section. */
  channels: ReactNode;
  onSaveFound: (f: FoundEntry) => void;
}

const pct = (db: number) => Math.min(100, Math.max(0, ((db - METER_MIN) / (METER_MAX - METER_MIN)) * 100));

/** "DMR" / "P25p1" -> short readable protocol name. */
export const protoName = (p: string) => (p.startsWith("P25") ? "P25" : p || "Dijital");

const accessText = (c: CallInfo) => (c.accessKind ? `${c.accessKind} ${c.accessValue}` : "");

/** Green / amber / red by how badly errors hurt voice. */
const berClass = (ber: number) => (ber < 2 ? "q-good" : ber < 5 ? "q-mid" : "q-bad");
const okClass = (ok: number) => (ok >= 95 ? "q-good" : ok >= 80 ? "q-mid" : "q-bad");

function QualityLine({ q }: { q: QualityInfo }) {
  if (q.berPct === null && q.voiceOkPct === null) return null;
  return (
    <div className="quality" title="Konuşma sırasındaki çözme kalitesi">
      {q.berPct !== null && (
        <span className={berClass(q.berPct)}>BER {q.berPct.toFixed(1)}%</span>
      )}
      {q.voiceOkPct !== null && (
        <span className={okClass(q.voiceOkPct)}>Sağlam kare %{q.voiceOkPct.toFixed(0)}</span>
      )}
    </div>
  );
}

/** Measured signal signature: "Tahmin: DMR" plus the numbers behind it. */
function IdentLine({ id, vfoHz, onTune }: { id: SignalIdent; vfoHz: number; onTune: (hz: number) => void }) {
  // Radios are often a few kHz off the dial; offer the measured centre (on a 6.25 kHz grid if close).
  const centre = vfoHz + id.offsetHz;
  const grid = Math.round(centre / 6250) * 6250;
  const target = Math.abs(grid - centre) < 600 ? grid : Math.round(centre / 100) * 100;
  const parts: string[] = [];
  if (id.family === "fsk" && id.levels && id.symbolRate) parts.push(`${id.levels}FSK ${id.symbolRate}`);
  if (id.family === "psk" && id.symbolRate) parts.push(`PSK ${(id.symbolRate / 1000).toFixed(id.symbolRate % 1000 ? 1 : 0)}k sembol/sn`);
  if (id.deviationHz && id.family !== "psk") parts.push(`±${(id.deviationHz / 1000).toFixed(1)} kHz`);
  if (id.bandwidthHz > 0) parts.push(`${(id.bandwidthHz / 1000).toFixed(1)} kHz genişlik`);
  if (id.tdma) parts.push("TDMA");
  if (id.ctcssHz) parts.push(`CTCSS ${id.ctcssHz} Hz`);
  return (
    <div className="ident" title={`SNR ${id.snrDb.toFixed(0)} dB${id.note ? ` · ${id.note}` : ""}`}>
      <div>
        <span className="muted">Tahmin:</span> <b>{id.label}</b>
      </div>
      {parts.length > 0 && <div className="ident-sub">{parts.join(" · ")}</div>}
      {id.note && <div className="ident-sub">{id.note}</div>}
      {Math.abs(id.offsetHz) > 1500 && (
        <button className="link ident-fix" onClick={() => onTune(target)} title="Sinyalin ölçülen merkezine git">
          Sinyal {(id.offsetHz / 1000).toFixed(1)} kHz kayık · {formatMHz(target, 5)} MHz'e git
        </button>
      )}
    </div>
  );
}

export function SidePanel({
  running,
  vfoHz,
  mode,
  squelch,
  calls,
  quality,
  history,
  found,
  lockouts,
  onLockout,
  onClearLockouts,
  onTune,
  protocols,
  onProtocols,
  ident,
  channels,
  onSaveFound,
}: Props) {
  // Sample the frame bus at ~8 Hz; enough for a readable meter without re-rendering at 25 fps.
  const [level, setLevel] = useState<{ db: number; open: boolean } | null>(null);
  useEffect(() => {
    const t = setInterval(() => {
      const f = frameBus.latest;
      setLevel(running && f ? { db: f.channelDb, open: f.squelchOpen } : null);
    }, 125);
    return () => clearInterval(t);
  }, [running]);

  const digital = mode === "digital";
  const shown = calls.filter((c) => c.protocol || c.talkgroup || c.source);
  const badge = digital && shown[0] ? protoName(shown[0].protocol) : modeInfo(mode).label;

  return (
    <aside className="side">
      <section className="card now">
        <div className="card-head">
          <span>Şu an</span>
          <span className="badge">{badge}</span>
        </div>
        {digital && <ProtocolChips value={protocols} onChange={onProtocols} />}
        <div className="now-freq">{formatMHz(vfoHz, 4)} <small>MHz</small></div>
        <div className="meter" title="Kanal sinyal seviyesi">
          <div className={level?.open ? "meter-fill open" : "meter-fill"} style={{ width: `${level ? pct(level.db) : 0}%` }} />
          {squelch !== null && (!digital || protocols.some(isAnalog)) && (
            <div className="meter-mark" style={{ left: `${pct(squelch)}%` }} title="Squelch eşiği" />
          )}
        </div>
        <div className="now-sub">
          {!running && "Durdu"}
          {running && level && !digital && <>Sinyal {level.db.toFixed(0)} dB · {level.open ? "ses açık" : "sessiz"}</>}
          {running && level && digital && <>Sinyal {level.db.toFixed(0)} dB</>}
        </div>

        {running && ident && ident.family !== "none" && <IdentLine id={ident} vfoHz={vfoHz} onTune={onTune} />}
        {digital && running && shown.length === 0 && <p className="hint">Dijital yayın bekleniyor…</p>}
        {digital &&
          shown.map((c) => (
            <div key={c.slot} className={c.active ? "call active" : "call"}>
              <div className="call-main">
                {c.talkgroup ? `TG ${c.talkgroup}` : "TG ?"}
                {c.source && <span> · ID {c.source}</span>}
              </div>
              <div className="call-sub">
                {protoName(c.protocol)}
                {c.slot > 0 && c.protocol === "DMR" && ` · Slot ${c.slot}`}
                {accessText(c) && ` · ${accessText(c)}`}
                {!c.active && " · bitti"}
              </div>
              {c.active && quality && <QualityLine q={quality} />}
              {c.encrypted && <div className="call-warn">Şifreli: ses çözülemez</div>}
              {c.emergency && <div className="call-warn">ACİL DURUM</div>}
            </div>
          ))}
      </section>

      {channels}

      {digital && (
        <section>
          <div className="section-title">Son çağrılar</div>
          {history.length === 0 && <p className="hint">Henüz çağrı yok.</p>}
          <div className="list">
            {history.map((h, i) => (
              <button key={i} className="list-row" onClick={() => onTune(h.freqHz)} title="Bu frekansa git">
                <span className="mono">{h.time}</span>
                <span>{protoName(h.protocol)}</span>
                <span>TG {h.talkgroup || "?"}</span>
                <span className="muted">{h.encrypted ? "🔒" : h.source}</span>
              </button>
            ))}
          </div>
        </section>
      )}

      <section className="found">
        <div className="section-title">
          Bulunanlar
          {lockouts.length > 0 && (
            <button className="link" onClick={onClearLockouts} title="Kilitli frekansları tekrar taramaya kat">
              kilitli: {lockouts.length} · temizle
            </button>
          )}
        </div>
        {found.length === 0 && <p className="hint">Tarama yapınca aktif frekanslar burada listelenir.</p>}
        <div className="list">
          {found.map((f) => (
            <div key={f.freqHz} className={f.freqHz === vfoHz ? "found-row current" : "found-row"}>
              <button className="found-main" onClick={() => onTune(f.freqHz)} title="Bu frekansa git (taramayı durdurur)">
                <span className="mono">{formatMHz(f.freqHz, 4)}</span>
                <span className={f.protocol ? "proto" : "muted"}>
                  {f.protocol ? protoName(f.protocol) : f.guess ? `${f.guess}?` : f.undecoded ? "çözülemedi" : ""}
                  {f.encrypted && <span className="enc" title="Şifreli yayın: ses çözülemez"> 🔒 şifreli</span>}
                </span>
                <span className="muted found-meta">+{f.maxDb.toFixed(0)} dB · {f.count}× · {ago(f.lastSeen)}</span>
              </button>
              <button className="icon add" onClick={() => onSaveFound(f)} title="Kanal olarak kaydet">
                ＋
              </button>
              <button className="icon lock" onClick={() => onLockout(f.freqHz)} title="Kilitle: tarama bu frekansta durmasın">
                ⊘
              </button>
            </div>
          ))}
        </div>
      </section>
    </aside>
  );
}
