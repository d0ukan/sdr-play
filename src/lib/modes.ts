import type { Mode } from "./ipc";

/** User-facing modes. Labels are kept plain on purpose. */
export const MODES: { id: Mode; label: string; title: string; bandwidth: number; step: number }[] = [
  {
    id: "digital",
    label: "Dijital",
    title: "DMR, P25, NXDN, D-Star, YSF, dPMR (otomatik tanır)",
    bandwidth: 12_500,
    step: 12_500,
  },
  { id: "nfm", label: "FM", title: "Telsiz (dar bant FM)", bandwidth: 12_500, step: 12_500 },
  { id: "am", label: "AM", title: "AM (havacılık vb.)", bandwidth: 10_000, step: 25_000 },
  { id: "wfm", label: "Radyo", title: "FM radyo yayını", bandwidth: 200_000, step: 100_000 },
];

export const modeInfo = (m: Mode) => MODES.find((x) => x.id === m)!;
