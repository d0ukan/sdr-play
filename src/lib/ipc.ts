// Typed wrappers around the Rust commands.
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Mode = "nfm" | "am" | "wfm" | "digital";

/** One slot's call as reported by the digital decoder. */
export interface CallInfo {
  slot: number;
  active: boolean;
  protocol: string;
  talkgroup: string;
  source: string;
  accessKind: string;
  accessValue: string;
  encrypted: boolean;
  emergency: boolean;
  elapsedMs: number;
}

export interface DeviceInfo {
  index: number;
  name: string;
  manufacturer: string;
  product: string;
  serial: string;
}

export interface StartConfig {
  deviceIndex: number;
  centerHz: number;
  vfoOffsetHz: number;
  sampleRate: number;
  /** Tenths of a dB; null = auto. */
  gain: number | null;
  ppm: number;
  fftSize: number;
  fps: number;
  mode: Mode;
  /** dBFS; null = squelch off. */
  squelchDb: number | null;
  volume: number;
  audio: boolean;
  protocols: Protocol[];
  /** Decode APRS in FM mode. */
  aprs: boolean;
}

export type Protocol = "dmr" | "p25" | "nxdn" | "dstar" | "ysf" | "dpmr" | "m17" | "fm" | "am";
/** Analog fallbacks among the protocol toggles. */
export const isAnalog = (p: Protocol) => p === "fm" || p === "am";
export const setProtocols = (protocols: Protocol[]) => invoke<void>("set_protocols", { protocols });

export interface StartInfo {
  tuner: string;
  /** Tenths of a dB. */
  gains: number[];
  sampleRate: number;
}

export interface Frame {
  centerHz: number;
  sampleRate: number;
  vfoOffsetHz: number;
  channelDb: number;
  squelchOpen: boolean;
  /** Tuner gain, tenths of a dB. */
  gainTenths: number;
  autoGain: boolean;
  bins: Float32Array; // dBFS, lowest frequency first
}

const HEADER_LEN = 24;

/** Must match `engine::Frame::to_bytes`. */
function parseFrame(buf: ArrayBuffer): Frame {
  const v = new DataView(buf);
  return {
    centerHz: v.getUint32(0, true),
    sampleRate: v.getUint32(4, true),
    vfoOffsetHz: v.getInt32(8, true),
    channelDb: v.getFloat32(12, true),
    squelchOpen: (v.getUint32(16, true) & 1) === 1,
    autoGain: (v.getUint32(16, true) & 2) === 2,
    gainTenths: v.getInt32(20, true),
    bins: new Float32Array(buf.slice(HEADER_LEN)),
  };
}

export const listDevices = () => invoke<DeviceInfo[]>("list_devices");

export function start(config: StartConfig, onFrame: (f: Frame) => void): Promise<StartInfo> {
  const channel = new Channel<ArrayBuffer>();
  channel.onmessage = (msg) => onFrame(parseFrame(msg));
  return invoke<StartInfo>("start", { args: config, onFrame: channel });
}

export const stop = () => invoke<void>("stop");
export const setTuning = (centerHz: number, vfoOffsetHz: number) =>
  invoke<void>("set_tuning", { centerHz: Math.round(centerHz), vfoOffsetHz: Math.round(vfoOffsetHz) });
export const setGain = (gain: number | null) => invoke<void>("set_gain", { gain });
export const setPpm = (ppm: number) => invoke<void>("set_ppm", { ppm });
export const setFftSize = (size: number) => invoke<void>("set_fft_size", { size });
export const setMode = (mode: Mode) => invoke<void>("set_mode", { mode });
export const setSquelch = (squelchDb: number | null) => invoke<void>("set_squelch", { squelchDb });
/** Returns the file path being written. */
export const startRecording = (centerHz: number, vfoOffsetHz: number) =>
  invoke<string>("start_recording", { centerHz: Math.round(centerHz), vfoOffsetHz: Math.round(vfoOffsetHz) });
export const stopRecording = () => invoke<void>("stop_recording");
export const setVolume =(volume: number) => invoke<void>("set_volume", { volume });

export interface EngineMessage {
  message: string;
  /** The receiver stopped. */
  fatal: boolean;
}

export interface ScanConfig {
  startHz: number;
  endHz: number;
  rasterHz: number;
  thresholdDb: number;
  hangMs: number;
  /** Digital mode: ignore narrow unmodulated carriers. */
  skipCarriers: boolean;
  /** Digital mode: what to do with a channel that never decodes. */
  undecoded: Undecoded;
  /** Memory scan: only these frequencies. */
  channels?: number[];
}

export type Undecoded = "skip" | "session" | "lock";

export type ScanEvent =
  | { kind: "status"; state: "off" | "sweeping" | "holding"; freqHz: number }
  | { kind: "hits"; hits: { freqHz: number; levelDb: number }[] }
  | { kind: "sweep"; durationMs: number }
  | { kind: "undecoded"; freqHz: number; locked: boolean };

export const startScan = (config: ScanConfig) => invoke<void>("start_scan", { config });
export const stopScan = () => invoke<void>("stop_scan");
export const scanSkip = () => invoke<void>("scan_skip");
export const setScanThreshold = (db: number) => invoke<void>("set_scan_threshold", { db });
export const setLockouts = (freqs: number[]) => invoke<void>("set_lockouts", { freqs });
export const onScanEvent = (cb: (e: ScanEvent) => void): Promise<UnlistenFn> =>
  listen<ScanEvent>("scan-event", (e) => cb(e.payload));

/** Live decode quality; fields are null when not measured for the current protocol. */
export interface QualityInfo {
  /** Share of voice frames that passed FEC, percent. */
  voiceOkPct: number | null;
  /** Voice bit error rate, percent (P25). */
  berPct: number | null;
}

export const onDecoderQuality = (cb: (q: QualityInfo) => void): Promise<UnlistenFn> =>
  listen<QualityInfo>("decoder-quality", (e) => cb(e.payload));

export const onDecoderCalls =(cb: (calls: CallInfo[]) => void): Promise<UnlistenFn> =>
  listen<CallInfo[]>("decoder-calls", (e) => cb(e.payload));

export const onEngineMessage =(cb: (m: EngineMessage) => void): Promise<UnlistenFn> =>
  listen<EngineMessage>("engine-message", (e) => cb(e.payload));

/** One row of the persistent call log. */
export interface CallRow {
  id: number;
  startMs: number;
  durationMs: number;
  freqHz: number;
  protocol: string;
  talkgroup: string;
  source: string;
  access: string;
  slot: number;
  encrypted: boolean;
  emergency: boolean;
  berPct: number | null;
  active: boolean;
  /** Transmissions merged into this row. */
  count: number;
  /** Start of the newest merged transmission. */
  lastMs: number;
}

export interface LogFilter {
  fromMs?: number;
  toMs?: number;
  protocol?: string;
  text?: string;
  limit?: number;
  /** Merge back-to-back transmissions of the same talker. */
  group?: boolean;
}

export const logQuery = (filter: LogFilter) => invoke<CallRow[]>("log_query", { filter });
export const logExport = (filter: LogFilter) => invoke<string>("log_export", { filter });
export const openLogDir = () => invoke<void>("open_log_dir");
export const openRecordingsDir = () => invoke<void>("open_recordings_dir");

/** Native menu item clicked (its id). */
export const onMenu = (cb: (id: string) => void): Promise<UnlistenFn> => listen<string>("menu", (e) => cb(e.payload));

/** One received APRS packet. */
export interface AprsPacket {
  timeMs: number;
  freqHz: number;
  source: string;
  dest: string;
  path: string;
  kind: "position" | "message" | "status" | "object" | "weather" | "telemetry" | "other";
  lat: number | null;
  lon: number | null;
  symbol: string;
  name: string;
  text: string;
  raw: string;
}

/** `protocol` filters by packet kind here. */
export const aprsQuery = (filter: LogFilter) => invoke<AprsPacket[]>("aprs_query", { filter });
export const setAprs = (on: boolean) => invoke<void>("set_aprs", { on });
export const openMap = (lat: number, lon: number) => invoke<void>("open_map", { lat, lon });
export const onAprsPacket = (cb: (p: AprsPacket) => void): Promise<UnlistenFn> =>
  listen<AprsPacket>("aprs-packet", (e) => cb(e.payload));

/** What the listened signal most likely is (measured, not decoded). */
export interface SignalIdent {
  label: string;
  family: "fm" | "am" | "fsk" | "psk" | "carrier" | "none";
  bandwidthHz: number;
  snrDb: number;
  symbolRate: number | null;
  levels: number | null;
  deviationHz: number | null;
  tdma: boolean;
  ctcssHz: number | null;
  /** Signal centre relative to the tuned frequency, Hz. */
  offsetHz: number;
  note: string;
}

export const onSignalIdent = (cb: (i: SignalIdent) => void): Promise<UnlistenFn> =>
  listen<SignalIdent>("signal-ident", (e) => cb(e.payload));
