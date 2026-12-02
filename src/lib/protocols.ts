import { isAnalog, type Protocol } from "./ipc";

/** Digital-mode protocol toggles, in display order. "fm"/"am" = analog when no digital call. */
export const PROTOCOLS: { id: Protocol; label: string }[] = [
  { id: "dmr", label: "DMR" },
  { id: "p25", label: "P25" },
  { id: "nxdn", label: "NXDN" },
  { id: "dstar", label: "D-Star" },
  { id: "ysf", label: "YSF" },
  { id: "dpmr", label: "dPMR" },
  { id: "m17", label: "M17" },
  { id: "fm", label: "FM" },
  { id: "am", label: "AM" },
];

export const DEFAULT_PROTOCOLS: Protocol[] = ["dmr", "p25"];
export const ALL_PROTOCOLS: Protocol[] = PROTOCOLS.map((p) => p.id);

/** Mirrors the engine: more than one protocol outside DMR/P25 needs dsd-neo's slower auto mode. */
export function isSlowMix(list: Protocol[]): boolean {
  const digital = list.filter((p) => !isAnalog(p));
  const fast = ["dmr", "p25"];
  if (digital.every((p) => fast.includes(p))) return false;
  if (digital.length === 1 && digital[0] !== "nxdn") return false;
  return true;
}
