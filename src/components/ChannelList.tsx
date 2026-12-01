import { useState } from "react";
import { formatMHz } from "../lib/format";
import { byBank, DEFAULT_BANK, type Channel } from "../lib/memory";
import { modeInfo } from "../lib/modes";
import { PROTOCOLS } from "../lib/protocols";

interface Props {
  channels: Channel[];
  vfoHz: number;
  /** Opens the save form (null = closed); the parent fills in the current frequency. */
  draft: Channel | null;
  onDraft: (c: Channel | null) => void;
  onSave: (c: Channel) => void;
  onRecall: (c: Channel) => void;
  onDelete: (id: string) => void;
  onScanToggle: (ids: string[], on: boolean) => void;
}

const protoText = (c: Channel) =>
  c.mode === "digital" && c.protocols?.length
    ? c.protocols.map((p) => PROTOCOLS.find((x) => x.id === p)?.label ?? p).join("+")
    : modeInfo(c.mode).label;

/** Saved channels, grouped by bank. Click to tune; ★ = included in memory scan. */
export function ChannelList(p: Props) {
  const [closed, setClosed] = useState<Set<string>>(new Set());
  const banks = byBank(p.channels);
  const bankNames = banks.map((b) => b[0]);
  const toggleOpen = (b: string) =>
    setClosed((s) => {
      const n = new Set(s);
      if (n.has(b)) n.delete(b);
      else n.add(b);
      return n;
    });

  return (
    <section className="channels">
      <div className="section-title">
        Kanallar
        {!p.draft && (
          <button className="link" onClick={() => p.onDraft({} as Channel)} title="Dinlenen frekansı kanal olarak kaydet (Ctrl+S)">
            ＋ bu frekansı kaydet
          </button>
        )}
      </div>
      {p.draft && <SaveForm draft={p.draft} banks={bankNames} onCancel={() => p.onDraft(null)} onSave={p.onSave} />}
      {p.channels.length === 0 && !p.draft && (
        <p className="hint">Sık dinlediğin frekansları kaydet; tek tıkla dön, tarayıcıda sadece onları tara.</p>
      )}
      <div className="list">
        {banks.map(([bank, list]) => {
          const allOn = list.every((c) => c.scan);
          return (
            <div key={bank}>
              {banks.length > 1 && (
                <div className="bank-head">
                  <button className="link" onClick={() => toggleOpen(bank)}>
                    {closed.has(bank) ? "▸" : "▾"} {bank} <span className="muted">({list.length})</span>
                  </button>
                  <button
                    className={allOn ? "icon star on" : "icon star"}
                    onClick={() => p.onScanToggle(list.map((c) => c.id), !allOn)}
                    title={allOn ? "Bu grubu taramadan çıkar" : "Bu grubun hepsini taramaya kat"}
                  >
                    ★
                  </button>
                </div>
              )}
              {!closed.has(bank) &&
                list.map((c) => (
                  <div key={c.id} className={c.freqHz === p.vfoHz ? "found-row current" : "found-row"}>
                    <button className="found-main" onClick={() => p.onRecall(c)} title="Bu kanala geç">
                      <span className="mono">{formatMHz(c.freqHz, 4)}</span>
                      <span className="ch-name">{c.name || "—"}</span>
                      <span className="muted found-meta">{protoText(c)}</span>
                    </button>
                    <button
                      className={c.scan ? "icon star on" : "icon star"}
                      onClick={() => p.onScanToggle([c.id], !c.scan)}
                      title={c.scan ? "Kanal taramasında (çıkarmak için tıkla)" : "Kanal taramasına kat"}
                    >
                      ★
                    </button>
                    <button className="icon lock" onClick={() => p.onDelete(c.id)} title="Kanalı sil">
                      ×
                    </button>
                  </div>
                ))}
            </div>
          );
        })}
      </div>
    </section>
  );
}

function SaveForm(p: { draft: Channel; banks: string[]; onCancel: () => void; onSave: (c: Channel) => void }) {
  const [name, setName] = useState(p.draft.name ?? "");
  const [bank, setBank] = useState(p.draft.bank || p.banks[0] || DEFAULT_BANK);
  const save = () => p.onSave({ ...p.draft, name: name.trim(), bank: bank.trim() || DEFAULT_BANK });
  return (
    <div className="save-form" onKeyDown={(e) => (e.key === "Enter" ? save() : e.key === "Escape" && p.onCancel())}>
      <div className="mono">
        {formatMHz(p.draft.freqHz, 5)} MHz · {modeInfo(p.draft.mode).label}
      </div>
      <input autoFocus placeholder="Ad (ör. Röle, Ekip 1)" value={name} onChange={(e) => setName(e.target.value)} />
      <input list="banks" placeholder="Grup" value={bank} onChange={(e) => setBank(e.target.value)} title="Grup: yeni bir ad yazabilirsin" />
      <datalist id="banks">
        {p.banks.map((b) => (
          <option key={b} value={b} />
        ))}
      </datalist>
      <div className="save-actions">
        <button className="btn" onClick={save}>Kaydet</button>
        <button className="btn" onClick={p.onCancel}>Vazgeç</button>
      </div>
    </div>
  );
}
