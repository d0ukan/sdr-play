/** Scan band presets. Channel grids start on a real channel so hits land on it. */
export interface Band {
  id: string;
  label: string;
  startHz: number;
  endHz: number;
  rasterHz: number;
}

export const BANDS: Band[] = [
  { id: "uhf", label: "UHF 400–470 MHz", startHz: 400_000_000, endHz: 470_000_000, rasterHz: 12_500 },
  { id: "70cm", label: "70 cm amatör 430–440", startHz: 430_000_000, endHz: 440_000_000, rasterHz: 12_500 },
  { id: "pmr446", label: "PMR446", startHz: 446_006_250, endHz: 446_193_750, rasterHz: 12_500 },
  { id: "2m", label: "2 m amatör 144–146", startHz: 144_000_000, endHz: 146_000_000, rasterHz: 12_500 },
  { id: "vhf", label: "VHF 136–174 MHz", startHz: 136_000_000, endHz: 174_000_000, rasterHz: 12_500 },
];

export const bandById = (id: string) => BANDS.find((b) => b.id === id) ?? BANDS[0];
