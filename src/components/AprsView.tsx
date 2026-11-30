import { useEffect, useState } from "react";
import * as ipc from "../lib/ipc";
import type { AprsPacket } from "../lib/ipc";
import { formatMHz } from "../lib/format";

const KINDS: { id: string; label: string }[] = [
  { id: "", label: "Tüm paketler" },
  { id: "position", label: "Konum" },
  { id: "message", label: "Mesaj" },
  { id: "status", label: "Durum" },
  { id: "object", label: "Nesne" },
  { id: "weather", label: "Hava" },
  { id: "telemetry", label: "Telemetri" },
  { id: "other", label: "Diğer" },
];
const kindLabel = (k: string) => KINDS.find((x) => x.id === k)?.label ?? k;

const when = (ms: number) => {
  const d = new Date(ms);
  const time = d.toLocaleTimeString("tr-TR");
  return new Date().toDateString() === d.toDateString() ? time : `${d.toLocaleDateString("tr-TR")} ${time}`;
};

const deg = (v: number, pos: string, neg: string) => `${Math.abs(v).toFixed(4)}° ${v >= 0 ? pos : neg}`;

interface Props {
  onClose: () => void;
  /** Tune to the APRS frequency in FM. */
  onTuneAprs: () => void;
  aprsFreqHz: number;
  /** The receiver is in FM mode, so packets can be decoded right now. */
  listening: boolean;
}

/** Received APRS packets: who, where, what. */
export function AprsView({ onClose, onTuneAprs, aprsFreqHz, listening }: Props) {
  const [text, setText] = useState("");
  const [kind, setKind] = useState("");
  const [rows, setRows] = useState<AprsPacket[]>([]);
  const [note, setNote] = useState("");

  useEffect(() => {
    let alive = true;
    const load = () =>
      ipc
        .aprsQuery({ text, protocol: kind, limit: 1000 })
        .then((r) => alive && setRows(r))
        .catch((e) => alive && setNote(String(e)));
    load();
    const t = setInterval(load, 2000);
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, [text, kind]);

  const stations = new Set(rows.map((r) => r.source)).size;

  return (
    <div className="logview">
      <div className="log-bar">
        <span className="log-title">APRS</span>
        <input className="log-search" placeholder="Ara: istasyon, nesne veya metin" value={text} onChange={(e) => setText(e.target.value)} autoFocus />
        <select value={kind} onChange={(e) => setKind(e.target.value)}>
          {KINDS.map((k) => (
            <option key={k.id} value={k.id}>{k.label}</option>
          ))}
        </select>
        <span className="muted">{rows.length} paket · {stations} istasyon</span>
        <span style={{ flex: 1 }} />
        {!listening && (
          <button className="btn" onClick={onTuneAprs} title="FM moduna geçer ve APRS frekansına gider">
            {formatMHz(aprsFreqHz, 3)} MHz'e git
          </button>
        )}
        <button className="icon log-close" onClick={onClose} title="Kapat (Esc)">✕</button>
      </div>
      {!listening && <div className="log-note">APRS yalnızca FM modunda çözülür. Dinlemek için APRS frekansına git.</div>}
      {note && (
        <div className="log-note" onClick={() => setNote("")}>{note}</div>
      )}
      <div className="log-table-wrap">
        <table className="log-table">
          <thead>
            <tr>
              <th>Zaman</th>
              <th>İstasyon</th>
              <th>Tür</th>
              <th>Konum</th>
              <th>İçerik</th>
              <th>Yol</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((r, i) => (
              <tr key={`${r.timeMs}-${i}`} title={r.raw}>
                <td className="mono">{when(r.timeMs)}</td>
                <td className="proto">{r.source}</td>
                <td>{kindLabel(r.kind)}</td>
                <td className="mono">
                  {r.lat !== null && r.lon !== null ? (
                    <button
                      className="link"
                      onClick={() => ipc.openMap(r.lat!, r.lon!).catch((e) => setNote(String(e)))}
                      title="Haritada aç (tarayıcı)"
                    >
                      {deg(r.lat, "K", "G")}, {deg(r.lon, "D", "B")}
                    </button>
                  ) : (
                    ""
                  )}
                </td>
                <td className="aprs-text">
                  {r.name && <b>{r.kind === "message" ? `→ ${r.name}: ` : `${r.name} · `}</b>}
                  {r.text}
                </td>
                <td className="muted">{r.path}</td>
              </tr>
            ))}
          </tbody>
        </table>
        {rows.length === 0 && (
          <p className="hint log-empty">
            Henüz paket yok. FM modunda {formatMHz(aprsFreqHz, 3)} MHz'i dinlerken gelen APRS paketleri burada görünür.
          </p>
        )}
      </div>
    </div>
  );
}
