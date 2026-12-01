import { useCallback, useEffect, useRef, useState } from "react";
import { SettingsPanel, type SettingsSection } from "./components/SettingsPanel";
import { LogView } from "./components/LogView";
import { AprsView } from "./components/AprsView";
import { ScanBar, type ScanState } from "./components/ScanBar";
import { SidePanel, protoName, type FoundEntry, type HistoryEntry } from "./components/SidePanel";
import { ChannelList } from "./components/ChannelList";
import { DEFAULT_BANK, MEMORY_BAND, newId, type Channel } from "./lib/memory";
import { bandById, customBand, CUSTOM_BAND } from "./lib/bands";
import { DEFAULT_PROTOCOLS } from "./lib/protocols";
import { Spectrum } from "./components/Spectrum";
import { TopBar } from "./components/TopBar";
import { Waterfall } from "./components/Waterfall";
import { frameBus } from "./lib/frameBus";
import * as ipc from "./lib/ipc";
import { modeInfo } from "./lib/modes";
import { formatMHz } from "./lib/format";
import { usePersistent } from "./lib/persist";
import { resetView, zoomAt } from "./lib/view";

const MIN_HZ = 24e6;
const MAX_HZ = 1766e6;
const SAMPLE_RATE = 2_400_000;
/** Keep the VFO this far inside the captured band before recentering. */
const EDGE_MARGIN = 0.42;
/** Hardware center sits this far from the VFO so the signal never lands on the DC spike. */
const DC_OFFSET = 250_000;
/** Closer than this to the center counts as "on DC". */
const DC_GUARD = 30_000;

/** Center frequency to use for `vfo`, keeping `center` when it still fits. */
function centerFor(vfo: number, center: number, halfBw: number): number {
  const off = Math.abs(vfo - center);
  if (off < DC_GUARD + halfBw || off + halfBw > SAMPLE_RATE * EDGE_MARGIN) {
    return Math.max(MIN_HZ, vfo + DC_OFFSET);
  }
  return center;
}

/** Current tuner gain, sampled from the frame stream twice a second. */
function GainReadout() {
  const [g, setG] = useState<{ tenths: number; auto: boolean } | null>(null);
  useEffect(() => {
    const t = setInterval(() => {
      const f = frameBus.latest;
      if (f) setG({ tenths: f.gainTenths, auto: f.autoGain });
    }, 500);
    return () => clearInterval(t);
  }, []);
  if (!g) return null;
  return (
    <span title="Alıcı kazancı. Otomatikte, sinyal çok güçlüyse kendiliğinden düşer.">
      Kazanç {(g.tenths / 10).toFixed(1)} dB{g.auto ? " (oto)" : ""}
    </span>
  );
}

export default function App() {
  const [devices, setDevices] = useState<ipc.DeviceInfo[]>([]);
  const [deviceIndex, setDeviceIndex] = useState(0);
  const [running, setRunning] = useState(false);
  const [logOpen, setLogOpen] = useState(false);
  const [aprsOpen, setAprsOpen] = useState(false);
  const [aprsCount, setAprsCount] = useState(0);
  const [ident, setIdent] = useState<ipc.SignalIdent | null>(null);
  const scanStateRef = useRef<ScanState>("off");
  const [info, setInfo] = useState<ipc.StartInfo | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settingsSection, setSettingsSection] = useState<SettingsSection>("device");
  const [message, setMessage] = useState<string | null>(null);
  const [fps, setFps] = useState(0);
  const frameCount = useRef(0);
  const [calls, setCalls] = useState<ipc.CallInfo[]>([]);
  const [quality, setQuality] = useState<ipc.QualityInfo | null>(null);
  const [history, setHistory] = useState<HistoryEntry[]>([]);
  const seenCalls = useRef(new Set<string>());
  const vfoRef = useRef(0);
  const [recStart, setRecStart] = useState<number | null>(null);
  // Scanner
  const [scanState, setScanState] = useState<ScanState>("off");
  const [scanFreq, setScanFreq] = useState(0);
  const [sweepMs, setSweepMs] = useState<number | null>(null);
  const [found, setFound] = useState<FoundEntry[]>([]);
  const [now, setNow] = useState(Date.now());

  // Persisted user settings
  const [vfoHz, setVfoHz] = usePersistent("vfoHz", 446_006_250);
  const [centerHz, setCenterHz] = usePersistent("centerHz", 446_006_250);
  const [mode, setModeState] = usePersistent<ipc.Mode>("mode", "nfm");
  const [step, setStep] = usePersistent("step", 12_500);
  const [volume, setVolumeState] = usePersistent("volume", 0.5);
  const [squelch, setSquelchState] = usePersistent<number | null>("squelch", null);
  const [gain, setGainState] = usePersistent<number | null>("gain", null);
  const [ppm, setPpmState] = usePersistent("ppm", 0);
  const [fftSize, setFftSizeState] = usePersistent("fftSize", 2048);
  const [dbMin, setDbMin] = usePersistent("dbMin", -60);
  const [dbMax, setDbMax] = usePersistent("dbMax", -10);
  const [autoLevelOn, setAutoLevelOn] = usePersistent("autoLevel", true);
  const [aprsOn, setAprsOn] = usePersistent("aprsOn", true);
  const [aprsFreq, setAprsFreq] = usePersistent("aprsFreqHz", 144_800_000);
  const [bandId, setBandId] = usePersistent("scanBand", "uhf");
  const [customRange, setCustomRange] = usePersistent("scanCustomRange", { start: 433, end: 434 });
  const [lockouts, setLockoutsState] = usePersistent<number[]>("lockouts", []);
  const [scanThreshold, setScanThreshold] = usePersistent("scanThresholdDb", 10);
  const [undecoded, setUndecoded] = usePersistent<ipc.Undecoded>("scanUndecoded", "skip");
  const [skipCarriers, setSkipCarriers] = usePersistent("scanSkipCarriers", true);
  const [protocols, setProtocolsState] = usePersistent<ipc.Protocol[]>("protocols", DEFAULT_PROTOCOLS);
  const [channels, setChannels] = usePersistent<Channel[]>("channels", []);
  const [draft, setDraft] = useState<Channel | null>(null);

  vfoRef.current = vfoHz;
  scanStateRef.current = scanState;

  // Escape closes the log or settings screen.
  useEffect(() => {
    if (!logOpen && !settingsOpen && !aprsOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      setLogOpen(false);
      setSettingsOpen(false);
      setAprsOpen(false);
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [logOpen, settingsOpen, aprsOpen]);

  // Signal identification; while the scanner holds, tag the found entry with it.
  useEffect(() => {
    const un = ipc.onSignalIdent((id) => {
      setIdent(id);
      if (id.family !== "none" && scanStateRef.current === "holding") {
        const hz = vfoRef.current;
        setFound((list) => list.map((f) => (f.freqHz === hz ? { ...f, guess: id.label } : f)));
      }
    });
    return () => {
      un.then((u) => u());
    };
  }, []);

  // APRS packets: count them and show the latest in the status bar.
  useEffect(() => {
    const un = ipc.onAprsPacket((p) => {
      setAprsCount((n) => n + 1);
      const what = p.kind === "message" ? `mesaj → ${p.name}` : p.kind === "position" ? "konum" : p.kind;
      setMessage(`APRS: ${p.source} · ${what}${p.text ? ` · ${p.text.slice(0, 60)}` : ""}`);
    });
    return () => {
      un.then((u) => u());
    };
  }, []);

  const report = (e: unknown) => setMessage(String(e));

  const refreshDevices = useCallback(() => {
    ipc.listDevices().then(setDevices).catch(report);
  }, []);

  useEffect(() => {
    refreshDevices();
    const unlisten = ipc.onEngineMessage(({ message, fatal }) => {
      setMessage(message);
      if (fatal) setRunning(false);
    });
    const unlistenCalls = ipc.onDecoderCalls((list) => {
      setCalls(list);
      // Log each new active call once (key = who talked to whom on which slot).
      const fresh: HistoryEntry[] = [];
      const active = new Set<string>();
      for (const c of list) {
        if (!c.active || !(c.talkgroup || c.source)) continue;
        const key = `${c.protocol}|${c.slot}|${c.talkgroup}|${c.source}`;
        active.add(key);
        if (!seenCalls.current.has(key)) {
          fresh.push({ ...c, time: new Date().toLocaleTimeString("tr-TR"), freqHz: vfoRef.current });
        }
      }
      seenCalls.current = active;
      if (fresh.length) {
        setHistory((h) => [...fresh, ...h].slice(0, 30));
        // Tag the found-list entry with the protocol decoded there.
        const proto = fresh[0].protocol;
        const enc = fresh.some((c) => c.encrypted);
        const hz = vfoRef.current;
        setFound((list) =>
          list.map((f) => (f.freqHz === hz ? { ...f, protocol: proto, encrypted: f.encrypted || enc } : f)),
        );
      }
    });
    const unlistenQuality = ipc.onDecoderQuality(setQuality);
    const unlistenScan = ipc.onScanEvent((ev) => {
      if (ev.kind === "status") {
        setScanState(ev.state);
        setScanFreq(ev.freqHz);
        if (ev.state === "holding") {
          // Mirror the engine's tuning so the display and logs follow the scanner.
          setVfoHz(ev.freqHz);
          setCenterHz(ev.freqHz + 250_000);
        }
      } else if (ev.kind === "undecoded") {
        setFound((list) => list.map((f) => (f.freqHz === ev.freqHz ? { ...f, undecoded: true } : f)));
        if (ev.locked) setLockoutsState((l) => (l.includes(ev.freqHz) ? l : [...l, ev.freqHz]));
      } else if (ev.kind === "sweep") {
        setSweepMs(ev.durationMs);
      } else if (ev.kind === "hits") {
        const now = Date.now();
        setFound((list) => {
          const next = [...list];
          for (const h of ev.hits) {
            const i = next.findIndex((f) => f.freqHz === h.freqHz);
            if (i >= 0) {
              const f = next[i];
              next[i] = { ...f, count: f.count + 1, maxDb: Math.max(f.maxDb, h.levelDb), lastSeen: now };
            } else {
              next.push({ freqHz: h.freqHz, maxDb: h.levelDb, count: 1, lastSeen: now });
            }
          }
          return next.sort((a, b) => b.lastSeen - a.lastSeen).slice(0, 100);
        });
      }
    });
    const counter = frameBus.subscribe(() => frameCount.current++);
    const timer = setInterval(() => {
      setFps(frameCount.current);
      frameCount.current = 0;
      setNow(Date.now());
    }, 1000);
    return () => {
      unlisten.then((u) => u());
      unlistenCalls.then((u) => u());
      unlistenQuality.then((u) => u());
      unlistenScan.then((u) => u());
      counter();
      clearInterval(timer);
    };
  }, [refreshDevices]);

  const whenRunning = (fn: () => Promise<void>) => {
    if (running) fn().catch(report);
  };

  const start = async () => {
    setMessage(null);
    const center = centerFor(vfoHz, centerHz, modeInfo(mode).bandwidth / 2);
    setCenterHz(center);
    try {
      const i = await ipc.start(
        {
          deviceIndex,
          centerHz: center,
          vfoOffsetHz: vfoHz - center,
          sampleRate: SAMPLE_RATE,
          gain,
          ppm,
          fftSize,
          fps: 25,
          mode,
          squelchDb: squelch,
          volume,
          audio: true,
          protocols,
          aprs: aprsOn,
        },
        (f) => frameBus.push(f),
      );
      setInfo(i);
      setRunning(true);
    } catch (e) {
      report(e);
      refreshDevices();
    }
  };

  const stop = async () => {
    await ipc.stop().catch(report);
    setRunning(false);
    setCalls([]);
    setQuality(null);
    setRecStart(null);
    setScanState("off");
    setIdent(null);
  };

  /** Moves the listening frequency; recenters the hardware only when the VFO nears the band edge. */
  const tune = (hz: number, snap = false) => {
    let vfo = Math.min(MAX_HZ, Math.max(MIN_HZ, Math.round(hz)));
    if (snap) vfo = Math.round(vfo / step) * step;
    const center = centerFor(vfo, centerHz, modeInfo(mode).bandwidth / 2);
    setVfoHz(vfo);
    setCenterHz(center);
    whenRunning(() => ipc.setTuning(center, vfo - center));
  };

  const changeMode = (m: ipc.Mode) => {
    setModeState(m);
    setStep(modeInfo(m).step);
    whenRunning(() => ipc.setMode(m));
  };

  // Automatic colour range: follow the noise floor and the strongest signal, in
  // 5 dB steps so the display does not flicker.
  const levelRef = useRef({ dbMin, dbMax });
  levelRef.current = { dbMin, dbMax };
  useEffect(() => {
    if (!autoLevelOn || !running) return;
    let floorAvg: number | null = null;
    let peakAvg: number | null = null;
    const t = setInterval(() => {
      const f = frameBus.latest;
      if (!f) return;
      const sorted = Array.from(f.bins).sort((a, b) => a - b);
      const floor = sorted[Math.floor(sorted.length * 0.2)];
      const peak = sorted[sorted.length - 1];
      floorAvg = floorAvg === null ? floor : 0.7 * floorAvg + 0.3 * floor;
      peakAvg = peakAvg === null ? peak : Math.max(peak, 0.9 * peakAvg + 0.1 * peak);
      const min = Math.floor((floorAvg - 5) / 5) * 5;
      const max = Math.min(min + 70, Math.max(min + 35, Math.ceil((peakAvg + 3) / 5) * 5));
      const cur = levelRef.current;
      if (Math.abs(min - cur.dbMin) >= 5) setDbMin(min);
      if (Math.abs(max - cur.dbMax) >= 5) setDbMax(max);
    }, 700);
    return () => clearInterval(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [autoLevelOn, running]);

  const autoLevel = () => {
    const f = frameBus.latest;
    if (!f) return;
    const sorted = Array.from(f.bins).sort((a, b) => a - b);
    const floor = sorted[Math.floor(sorted.length * 0.2)];
    const peak = sorted[sorted.length - 1];
    setDbMin(Math.floor((floor - 5) / 5) * 5);
    setDbMax(Math.ceil((Math.max(peak, floor + 30) + 5) / 5) * 5);
  };

  const toggleRecording = async () => {
    try {
      if (recStart !== null) {
        await ipc.stopRecording();
        setRecStart(null);
      } else {
        const path = await ipc.startRecording(centerHz, vfoHz - centerHz);
        setRecStart(Date.now());
        setMessage(`Ham sinyal kaydediliyor: ${path}`);
      }
    } catch (e) {
      report(e);
    }
  };

  const memoryFreqs = [...new Set(channels.filter((c) => c.scan).map((c) => c.freqHz))];

  const startScan = async () => {
    let band;
    if (bandId === MEMORY_BAND) {
      if (memoryFreqs.length === 0) {
        report("Taramaya katılmış kanal yok: Kanallar listesinde ★ işaretle.");
        return;
      }
      band = { startHz: Math.min(...memoryFreqs), endHz: Math.max(...memoryFreqs), rasterHz: 12_500 };
    } else {
      band = bandId === CUSTOM_BAND ? customBand(customRange.start, customRange.end) : bandById(bandId);
    }
    if (typeof band === "string") {
      report(band);
      return;
    }
    setSweepMs(null);
    try {
      await ipc.setLockouts(lockouts);
      await ipc.startScan({
        startHz: band.startHz,
        endHz: band.endHz,
        rasterHz: band.rasterHz,
        thresholdDb: scanThreshold,
        hangMs: 2000,
        skipCarriers,
        undecoded,
        channels: bandId === MEMORY_BAND ? memoryFreqs : [],
      });
    } catch (e) {
      report(e);
    }
  };

  const lockout = (hz: number) => {
    const next = [...new Set([...lockouts, hz])];
    setLockoutsState(next);
    whenRunning(async () => {
      await ipc.setLockouts(next);
      if (scanState === "holding" && scanFreq === hz) await ipc.scanSkip();
    });
  };

  const clearLockouts = () => {
    setLockoutsState([]);
    whenRunning(() => ipc.setLockouts([]));
  };

  const changeProtocols = (p: ipc.Protocol[]) => {
    setProtocolsState(p);
    whenRunning(() => ipc.setProtocols(p));
  };

  // Channel memory
  const openDraft = (hz = vfoHz, name = "") =>
    setDraft({
      id: newId(),
      name,
      freqHz: hz,
      mode,
      protocols: mode === "digital" ? protocols : undefined,
      bank: "",
      scan: true,
    });

  const saveChannel = (c: Channel) => {
    setChannels((list) => {
      // Same frequency and mode: update the existing slot instead of duplicating it.
      const i = list.findIndex((x) => x.freqHz === c.freqHz && x.mode === c.mode);
      if (i < 0) return [...list, c];
      const next = [...list];
      next[i] = { ...c, id: list[i].id };
      return next;
    });
    setDraft(null);
    setMessage(`Kanal kaydedildi: ${c.name || formatMHz(c.freqHz, 4) + " MHz"} (${c.bank || DEFAULT_BANK})`);
  };

  const recall = (c: Channel) => {
    if (c.mode !== mode) changeMode(c.mode);
    if (c.mode === "digital" && c.protocols?.length) changeProtocols(c.protocols);
    tune(c.freqHz);
  };

  const changeThreshold = (db: number) => {
    setScanThreshold(db);
    if (scanState !== "off") whenRunning(() => ipc.setScanThreshold(db));
  };

  const toggleLog = () => {
    setSettingsOpen(false);
    setAprsOpen(false);
    setLogOpen(!logOpen);
  };

  const toggleAprs = () => {
    setSettingsOpen(false);
    setLogOpen(false);
    setAprsOpen(!aprsOpen);
  };

  const tuneAprs = () => {
    if (mode !== "nfm") changeMode("nfm");
    tune(aprsFreq);
  };

  const changeAprsOn = (on: boolean) => {
    setAprsOn(on);
    whenRunning(() => ipc.setAprs(on));
  };

  const toggleSettings = (section?: SettingsSection) => {
    const open = section !== undefined || !settingsOpen;
    if (open) refreshDevices();
    if (section) setSettingsSection(section);
    setLogOpen(false);
    setAprsOpen(false);
    setSettingsOpen(open);
  };

  const exportLog = async () => {
    try {
      const path = await ipc.logExport({ group: true, limit: 10000 });
      setMessage(`CSV kaydedildi: ${path}`);
    } catch (e) {
      report(e);
    }
  };

  // Native menu: always act on the latest state.
  const onMenuRef = useRef<(id: string) => void>(() => {});
  onMenuRef.current = (id: string) => {
    const modes: Record<string, ipc.Mode> = { mode_digital: "digital", mode_nfm: "nfm", mode_am: "am", mode_wfm: "wfm" };
    if (modes[id]) return changeMode(modes[id]);
    switch (id) {
      case "start":
        if (running) stop();
        else if (canStart) start();
        break;
      case "record":
        if (running) toggleRecording();
        break;
      case "save_channel":
        openDraft();
        break;
      case "export_csv":
        exportLog();
        break;
      case "open_logs":
        ipc.openLogDir().catch(report);
        break;
      case "open_recordings":
        ipc.openRecordingsDir().catch(report);
        break;
      case "log":
        toggleLog();
        break;
      case "aprs":
        toggleAprs();
        break;
      case "aprs_tune":
        tuneAprs();
        break;
      case "settings":
        toggleSettings();
        break;
      case "shortcuts":
        toggleSettings("about");
        break;
      case "zoom_in":
        zoomAt(0.5, 2);
        break;
      case "zoom_out":
        zoomAt(0.5, 0.5);
        break;
      case "zoom_reset":
        resetView();
        break;
      case "scan":
        if (scanState !== "off") ipc.stopScan().catch(report);
        else if (running) startScan();
        break;
      case "scan_skip":
        if (scanState === "holding") ipc.scanSkip().catch(report);
        break;
      case "clear_lockouts":
        clearLockouts();
        break;
    }
  };
  useEffect(() => {
    const un = ipc.onMenu((id) => onMenuRef.current(id));
    return () => {
      un.then((u) => u());
    };
  }, []);

  const canStart = devices.length > 0;

  return (
    <div className="app">
      <TopBar
        running={running}
        canStart={canStart}
        onStart={start}
        onStop={stop}
        vfoHz={vfoHz}
        step={step}
        onTune={(hz) => tune(hz)}
        mode={mode}
        showSquelch={mode !== "digital" || protocols.some(ipc.isAnalog)}
        onMode={changeMode}
        volume={volume}
        onVolume={(v) => {
          setVolumeState(v);
          whenRunning(() => ipc.setVolume(v));
        }}
        squelch={squelch}
        onSquelch={(s) => {
          setSquelchState(s);
          whenRunning(() => ipc.setSquelch(s));
        }}
        settingsOpen={settingsOpen}
        logOpen={logOpen}
        onToggleLog={toggleLog}
        aprsOpen={aprsOpen}
        onToggleAprs={toggleAprs}
        onToggleSettings={() => toggleSettings()}
      />
      <div className="main">
        <div className="display">
          {!running && (
            <div className="overlay">
              {canStart ? "Başlamak için ▶ Başlat'a bas" : "SDR bulunamadı. Takılı olduğundan emin ol, sonra ⚙ Ayarlar'ı aç."}
            </div>
          )}
          <Spectrum
            dbMin={dbMin}
            dbMax={dbMax}
            channelBw={modeInfo(mode).bandwidth}
            onTune={(hz) => tune(hz, true)}
            onStepTune={(d) => tune(vfoHz + d * step)}
            hideVfo={scanState === "sweeping"}
          />
          {settingsOpen || logOpen || aprsOpen ? (
            <div className="pane screen">
            {settingsOpen && (
              <SettingsPanel
                section={settingsSection}
                onSection={setSettingsSection}
                onClose={() => setSettingsOpen(false)}
                protocols={protocols}
                onProtocols={changeProtocols}
                scanThreshold={scanThreshold}
                onScanThreshold={changeThreshold}
                onOpenLogDir={() => ipc.openLogDir().catch(report)}
                aprsOn={aprsOn}
                onAprsOn={changeAprsOn}
                aprsFreqHz={aprsFreq}
                onAprsFreq={setAprsFreq}
                onTuneAprs={tuneAprs}
                onOpenRecDir={() => ipc.openRecordingsDir().catch(report)}
                devices={devices}
                deviceIndex={deviceIndex}
                onDeviceIndex={setDeviceIndex}
                running={running}
                step={step}
                onStep={setStep}
                gains={info?.gains ?? []}
                gain={gain}
                onGain={(g) => {
                  setGainState(g);
                  whenRunning(() => ipc.setGain(g));
                }}
                ppm={ppm}
                onPpm={(p) => {
                  setPpmState(p);
                  whenRunning(() => ipc.setPpm(p));
                }}
                fftSize={fftSize}
                onFftSize={(n) => {
                  setFftSizeState(n);
                  whenRunning(() => ipc.setFftSize(n));
                }}
                undecoded={undecoded}
                onUndecoded={setUndecoded}
                skipCarriers={skipCarriers}
                onSkipCarriers={setSkipCarriers}
                dbMin={dbMin}
                dbMax={dbMax}
                onDbRange={(min, max) => {
                  if (max > min) {
                    setDbMin(min);
                    setDbMax(max);
                  }
                }}
                onAutoLevel={autoLevel}
                autoLevel={autoLevelOn}
                onAutoLevelMode={setAutoLevelOn}
              />
            )}
            {aprsOpen && (
              <AprsView
                onClose={() => setAprsOpen(false)}
                onTuneAprs={tuneAprs}
                aprsFreqHz={aprsFreq}
                listening={running && mode === "nfm" && aprsOn}
              />
            )}
            {logOpen && (
              <LogView
                onClose={() => setLogOpen(false)}
                onTune={(hz) => {
                  setLogOpen(false);
                  tune(hz);
                }}
              />
            )}
            </div>
          ) : (
            <Waterfall dbMin={dbMin} dbMax={dbMax} onTune={(hz) => tune(hz, true)} />
          )}
        </div>
        <SidePanel
          running={running}
          vfoHz={vfoHz}
          mode={mode}
          squelch={squelch}
          calls={calls}
          quality={quality}
          history={history}
          found={found.filter((f) => !lockouts.includes(f.freqHz))}
          lockouts={lockouts}
          onLockout={lockout}
          onClearLockouts={clearLockouts}
          onTune={(hz) => tune(hz)}
          protocols={protocols}
          onProtocols={changeProtocols}
          ident={ident}
          onSaveFound={(f) => openDraft(f.freqHz, f.protocol ? protoName(f.protocol) : "")}
          channels={
            <ChannelList
              channels={channels}
              vfoHz={vfoHz}
              draft={draft}
              onDraft={(c) => (c ? openDraft() : setDraft(null))}
              onSave={saveChannel}
              onRecall={recall}
              onDelete={(id) => setChannels((l) => l.filter((c) => c.id !== id))}
              onScanToggle={(ids, on) =>
                setChannels((l) => l.map((c) => (ids.includes(c.id) ? { ...c, scan: on } : c)))
              }
            />
          }
        />
      </div>
      <ScanBar
        running={running}
        bandId={bandId}
        onBand={setBandId}
        threshold={scanThreshold}
        onThreshold={changeThreshold}
        memoryCount={memoryFreqs.length}
        customStart={customRange.start}
        customEnd={customRange.end}
        onCustom={(start, end) => setCustomRange({ start, end })}
        state={scanState}
        freqHz={scanFreq}
        sweepMs={sweepMs}
        onStart={startScan}
        onStop={() => ipc.stopScan().catch(report)}
        onSkip={() => ipc.scanSkip().catch(report)}
      />
      <div className="statusbar">
        <span className={running ? "dot on" : "dot"} />
        <span>{running ? "Çalışıyor" : "Durdu"}</span>
        {info && <span>{devices[deviceIndex]?.product || "SDR"} · {info.tuner}</span>}
        {running && <span>{fps} fps</span>}
        {running && <GainReadout />}
        {aprsCount > 0 && (
          <button className="rec" onClick={toggleAprs} title="APRS paketlerini göster">
            APRS {aprsCount}
          </button>
        )}
        {running && (
          <button
            className={recStart !== null ? "rec on" : "rec"}
            onClick={toggleRecording}
            title="Ham sinyali (IQ) dosyaya kaydeder; test ve inceleme için"
          >
            {recStart !== null ? `■ Kaydı durdur (${Math.round((now - recStart) / 1000)} sn)` : "● Kaydet"}
          </button>
        )}
        {message && (
          <span className="message" onClick={() => setMessage(null)} title="Kapatmak için tıkla">
            {message}
          </span>
        )}
      </div>
    </div>
  );
}
