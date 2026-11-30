import type { Protocol } from "./ipc";

/** Digital-mode protocol toggles, in display order. "fm" = analog FM when no digital call. */
export const PROTOCOLS: { id: Protocol; label: string }[] = [
  { id: "dmr", label: "DMR" },
  { id: "p25", label: "P25" },
  { id: "nxdn", label: "NXDN" },
  { id: "dstar", label: "D-Star" },
  { id: "ysf", label: "YSF" },
  { id: "dpmr", label: "dPMR" },
  { id: "fm", label: "FM" },
];

export const DEFAULT_PROTOCOLS: Protocol[] = ["dmr", "p25"];
export const ALL_PROTOCOLS: Protocol[] = PROTOCOLS.map((p) => p.id);

/** Mirrors the engine: more than one protocol outside DMR/P25 needs dsd-neo's slower auto mode. */
export function isSlowMix(list: Protocol[]): boolean {
  const digital = list.filter((p) => p !== "fm");
  const fast = ["dmr", "p25"];
  if (digital.every((p) => fast.includes(p))) return false;
  if (digital.length === 1 && digital[0] !== "nxdn") return false;
  return true;
}
