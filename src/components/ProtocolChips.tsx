import type { Protocol } from "../lib/ipc";
import { ALL_PROTOCOLS, DEFAULT_PROTOCOLS, isSlowMix, PROTOCOLS } from "../lib/protocols";

interface Props {
  value: Protocol[];
  onChange: (v: Protocol[]) => void;
}

/** Which digital protocols to decode (and scan for). At least one stays on. */
export function ProtocolChips({ value, onChange }: Props) {
  const all = ALL_PROTOCOLS.every((p) => value.includes(p));
  const toggle = (id: Protocol) => {
    const next = value.includes(id) ? value.filter((p) => p !== id) : [...value, id];
    if (next.length > 0) onChange(next);
  };
  return (
    <div className="protocols">
      <div className="proto-chips">
        {PROTOCOLS.map((p) => (
          <button
            key={p.id}
            className={value.includes(p.id) ? "pchip on" : "pchip"}
            onClick={() => toggle(p.id)}
            title={p.id === "fm" || p.id === "am" ? `Dijital çağrı yokken analog ${p.label} da dinle` : `${p.label} çöz`}
          >
            {p.label}
          </button>
        ))}
        <button
          className={all ? "pchip on" : "pchip"}
          onClick={() => onChange(all ? DEFAULT_PROTOCOLS : ALL_PROTOCOLS)}
          title="Bütün protokoller"
        >
          Hepsi
        </button>
      </div>
      {isSlowMix(value) && <div className="proto-note">Çoklu protokol: kilitlenme 2–5 sn sürebilir</div>}
    </div>
  );
}
