import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import {
  TIERS,
  api,
  type HardwareProfile,
  type LiveMetrics,
  type ModelCatalog,
  type ProviderStatus,
  type QuickBoxStatus,
  type SafetyTier,
} from "../lib/api";
import { THEMES, type Appearance } from "../lib/theme";
import { mainGpu } from "../lib/decks";
import { bytes } from "../lib/format";
import { GraphicsSettings } from "./GraphicsSettings";
import { ModelPicker } from "./ModelPicker";

const LIVE_POLL_MS = 3000;

interface Props {
  appearance: Appearance;
  onAppearance: (a: Appearance) => void;
  quick: QuickBoxStatus | null;
  onQuick: (q: QuickBoxStatus) => void;
  hardware: HardwareProfile | null;
  provider: ProviderStatus | undefined;
  model: string;
  catalog: ModelCatalog | null;
  tier: SafetyTier;
  onModel: (model: string) => void;
  onRefreshModels: () => void;
  onProviderSettings: () => void;
}

/** Drawer › System: appearance, startup, AI routing and live load. */
export function SystemPanel(props: Props) {
  const { appearance, onAppearance } = props;
  const tier = TIERS.find((t) => t.id === props.tier);

  return (
    <div className="drawer-body system">
      <section className="sys-section" aria-label="Theme and appearance">
        <h3 className="sys-title">Theme &amp; appearance</h3>
        <div className="themes" role="radiogroup" aria-label="Color theme">
          {THEMES.map((t) => (
            <button
              key={t.id}
              role="radio"
              aria-checked={appearance.theme === t.id}
              className={`theme-card${appearance.theme === t.id ? " on" : ""}`}
              data-swatch={t.id}
              title={`${t.name}: ${t.tagline}`}
              onClick={() => onAppearance({ ...appearance, theme: t.id })}
            >
              <span className="swatch" aria-hidden />
              <span className="theme-text">
                <span className="theme-name">{t.name}</span>
                <span className="theme-tag">{t.tagline}</span>
              </span>
            </button>
          ))}
        </div>
        <label className="switch-row">
          <input
            type="checkbox"
            role="switch"
            checked={appearance.deepBlack}
            onChange={(e) => onAppearance({ ...appearance, deepBlack: e.currentTarget.checked })}
          />
          <span className="switch" aria-hidden />
          <span>
            Deep black
            <span className="muted small block">Near-black #030307 surfaces for maximum contrast. Off: softer obsidian.</span>
          </span>
        </label>
      </section>

      <section className="sys-section" aria-label="Startup and system">
        <GraphicsSettings />
        <HotkeyRow quick={props.quick} onQuick={props.onQuick} />
        <p className="muted small">
          Default: Alt + Space when it's free, else Ctrl + Alt + Space (PowerToys Run often owns Alt + Space). When Sovereign
          starts at sign-in it starts minimized to the tray.
        </p>
      </section>

      <section className="sys-section" aria-label="AI routing">
        <h3 className="sys-title">AI routing</h3>
        <div className="sys-row">
          <span>Active provider</span>
          <span className={`sys-value${props.provider?.ready ? " ok-text" : " warn-text"}`}>
            {props.provider ? `${props.provider.name}${props.provider.ready ? "" : " (not ready)"}` : "…"}
          </span>
        </div>
        <div className="field">
          <span className="field-label-text">Default model for {props.provider?.name ?? "this provider"}</span>
          <ModelPicker value={props.model} catalog={props.catalog} label="Default model" onChange={props.onModel} onRefresh={props.onRefreshModels} />
        </div>
        <div className="sys-row">
          <span>Safety tier</span>
          <span className={`tier-hint t-${props.tier}`}>
            Tier {tier?.n} · {tier?.label}
          </span>
        </div>
        <p className="muted small">Change the tier in the top bar. Tier 3 still asks before it turns on.</p>
        <button className="ghost small-btn" onClick={props.onProviderSettings}>
          Provider keys &amp; endpoints…
        </button>
      </section>

      <LiveLoad hardware={props.hardware} />
    </div>
  );
}

const MODIFIER_CODE = /^(Shift|Control|Alt|Meta|OS)(Left|Right)?$/;

type KeyLike = Pick<KeyboardEvent, "code" | "ctrlKey" | "altKey" | "shiftKey" | "metaKey"> & { key?: string };

/** "Ctrl+Alt+K" from a key press; `complete` is false while only modifiers are held. */
export function comboFromKey(e: KeyLike): { text: string; complete: boolean } {
  const mods = [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Win"].filter(Boolean) as string[];
  // Keys sent by macro tools or remote keyboards can come without a physical code.
  const code = e.code || (e.key && /^[a-z0-9]$/i.test(e.key) ? e.key.toUpperCase() : "");
  if (!code || MODIFIER_CODE.test(code)) return { text: [...mods, "…"].join("+"), complete: false };
  const key = code.replace(/^Key(?=[A-Z]$)/, "").replace(/^Digit(?=\d$)/, "");
  return { text: [...mods, key].join("+"), complete: true };
}

/** The Quick Box hotkey, with a recorder: click Change, press the new keys, Escape cancels. */
function HotkeyRow({ quick, onQuick }: { quick: QuickBoxStatus | null; onQuick: (q: QuickBoxStatus) => void }) {
  const [recording, setRecording] = useState(false);
  const [preview, setPreview] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const recorder = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (recording) recorder.current?.focus();
  }, [recording]);

  const save = async (hotkey: string | null) => {
    setBusy(true);
    setError(null);
    try {
      onQuick(await api.setQuickboxHotkey(hotkey));
      setRecording(false);
    } catch (e) {
      setError(String(e).replace(/^Error: /, ""));
      setPreview("");
    } finally {
      setBusy(false);
    }
  };

  const onKeyDown = (e: KeyboardEvent<HTMLButtonElement>) => {
    e.preventDefault();
    e.stopPropagation();
    if (busy || e.repeat) return;
    if (e.code === "Escape" && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey) {
      setRecording(false);
      return;
    }
    const combo = comboFromKey(e);
    setPreview(combo.text);
    if (combo.complete) void save(combo.text);
  };

  return (
    <>
      <div className="sys-row">
        <span>Quick bar hotkey</span>
        {recording ? (
          <button
            ref={recorder}
            className="hotkey-rec"
            aria-label="Press the new hotkey, or Escape to cancel"
            onKeyDown={onKeyDown}
            onBlur={() => !busy && setRecording(false)}
          >
            {preview || "Press keys…"}
          </button>
        ) : quick?.hotkey ? (
          <kbd>{quick.hotkey}</kbd>
        ) : (
          <span className="warn-text small">{quick?.hotkeyError ?? "…"}</span>
        )}
      </div>
      {!recording && (
        <div className="hotkey-actions">
          <button
            className="ghost small-btn"
            onClick={() => {
              setError(null);
              setPreview("");
              setRecording(true);
            }}
          >
            Change hotkey…
          </button>
          {quick?.hotkeyCustom && (
            <button className="ghost small-btn" disabled={busy} onClick={() => void save(null)}>
              Reset to default
            </button>
          )}
        </div>
      )}
      {error && (
        <p className="warn-text small" role="alert">
          {error}
        </p>
      )}
    </>
  );
}

function LiveLoad({ hardware }: { hardware: HardwareProfile | null }) {
  const [live, setLive] = useState<LiveMetrics | null>(null);

  useEffect(() => {
    let stopped = false;
    const tick = () =>
      api
        .liveMetrics()
        .then((m) => !stopped && setLive(m))
        .catch(() => {});
    tick();
    const t = setInterval(tick, LIVE_POLL_MS);
    return () => {
      stopped = true;
      clearInterval(t);
    };
  }, []);

  const gpu = mainGpu(hardware);
  return (
    <section className="sys-section" aria-label="Live telemetry">
      <h3 className="sys-title">Live telemetry</h3>
      {!live && <p className="muted small">Reading…</p>}
      {live && (
        <>
          <Bar label="CPU" value={live.cpuPercent} text={`${Math.round(live.cpuPercent)}%`} />
          {live.gpuPercent !== null && live.gpuPercent !== undefined && (
            <Bar label="GPU" value={live.gpuPercent} text={`${Math.round(live.gpuPercent)}%`} />
          )}
          <Bar label="Memory" value={live.memoryLoadPercent} text={`${bytes(live.memoryUsedBytes)} · ${live.memoryLoadPercent}%`} />
        </>
      )}
      {gpu && (
        <p className="muted small">
          GPU: {gpu.name}
          {gpu.integrated ? "" : ` · ${bytes(gpu.dedicatedVramBytes)} VRAM`}
        </p>
      )}
    </section>
  );
}

function Bar({ label, value, text }: { label: string; value: number; text: string }) {
  return (
    <div className="gauge mini">
      <span className="gauge-label">{label}</span>
      <meter min={0} max={100} low={70} high={90} optimum={0} value={Math.max(0, Math.min(100, value))} aria-label={`${label} load`} />
      <span className="gauge-text">{text}</span>
    </div>
  );
}
