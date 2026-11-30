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

/** Id of the user-defined range in the band picker. */
export const CUSTOM_BAND = "custom";
/** RTL-SDR V4 tuning range. */
export const MIN_MHZ = 24;
export const MAX_MHZ = 1766;

/** A scan band from a user range in MHz, or an error message. */
export function customBand(startMHz: number, endMHz: number): Band | string {
  if (!(startMHz >= MIN_MHZ && endMHz <= MAX_MHZ)) return `Aralık ${MIN_MHZ}–${MAX_MHZ} MHz içinde olmalı`;
  if (!(endMHz > startMHz)) return "Bitiş frekansı başlangıçtan büyük olmalı";
  return {
    id: CUSTOM_BAND,
    label: "Özel",
    startHz: Math.round(startMHz * 1e6),
    endHz: Math.round(endMHz * 1e6),
    rasterHz: 12_500,
  };
}
