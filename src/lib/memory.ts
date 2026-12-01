import type { Mode, Protocol } from "./ipc";

/** A saved channel: like a memory slot on a handheld radio. */
export interface Channel {
  id: string;
  name: string;
  freqHz: number;
  mode: Mode;
  /** Digital mode: protocols to decode on this channel. */
  protocols?: Protocol[];
  /** Group the channel belongs to ("Genel", "Amatör", …). */
  bank: string;
  /** Included in memory scanning. */
  scan: boolean;
}

export const DEFAULT_BANK = "Genel";
/** Band-picker id for scanning the saved channels. */
export const MEMORY_BAND = "memory";

export const newId = () => `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;

/** Channels grouped by bank, banks in first-seen order, channels by frequency. */
export function byBank(list: Channel[]): [string, Channel[]][] {
  const map = new Map<string, Channel[]>();
  for (const c of list) {
    const b = c.bank || DEFAULT_BANK;
    if (!map.has(b)) map.set(b, []);
    map.get(b)!.push(c);
  }
  return [...map.entries()].map(([b, cs]) => [b, cs.sort((x, y) => x.freqHz - y.freqHz)]);
}
