import { useEffect, useState } from "react";
import { api, type GpuMode, type GraphicsStatus } from "../lib/api";

const MODES: { id: GpuMode; label: string }[] = [
  { id: "default", label: "Windows default" },
  { id: "power_saving", label: "Power-saving GPU" },
  { id: "software", label: "Software rendering (no VRAM)" },
];

/** What each mode does on this PC, in plain words. */
function describe(mode: GpuMode, g: GraphicsStatus): string {
  switch (mode) {
    case "default":
      return "Windows decides which GPU draws Sovereign's window.";
    case "power_saving":
      return g.powerSavingGpu
        ? `Sovereign's window is drawn on ${g.powerSavingGpu}, leaving ${g.highPerformanceGpu ?? "your dedicated GPU"} free for games.`
        : `Sets Sovereign's Windows graphics preference to Power saving. This PC has no separate integrated GPU (Windows uses ${g.highPerformanceGpu ?? "the same GPU"} for both), so the window still draws on it; choose Software rendering to keep it at zero VRAM.`;
    case "software":
      return "The window is drawn on the CPU and uses no dedicated GPU memory, on any PC and even while open (WebView2 otherwise keeps about 150 MB of VRAM, also while hidden in the tray). Scrolling and animations are a little less smooth.";
  }
}

/** System › Startup & graphics: sign-in start, close-to-tray and which GPU draws Sovereign. Applies immediately. */
export function GraphicsSettings() {
  const [g, setG] = useState<GraphicsStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    api.graphicsStatus().then(setG).catch((e) => setError(String(e)));
  }, []);

  const apply = async (f: () => Promise<GraphicsStatus>) => {
    setBusy(true);
    setError(null);
    try {
      setG(await f());
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  if (!g) return error ? <p className="error-text">{error}</p> : null;

  return (
    <section aria-label="App and graphics">
      <h3 className="sys-title">Startup &amp; graphics</h3>
      <label className="check-row">
        <input
          type="checkbox"
          checked={g.closeToTray}
          disabled={busy}
          onChange={(e) => {
            const enabled = e.currentTarget.checked;
            void apply(() => api.setCloseToTray(enabled));
          }}
        />
        <span>Close to tray. The window's close button hides Sovereign in the notification area, where its windows stop drawing (no GPU work). Quit from the tray icon.</span>
      </label>
      <label className="check-row">
        <input
          type="checkbox"
          checked={g.autostart.enabled}
          disabled={busy}
          onChange={(e) => {
            const enabled = e.currentTarget.checked;
            void apply(() => api.setAutostart(enabled));
          }}
        />
        <span>
          Start when anyone signs in to Windows. Sovereign opens in the tray, elevated with no UAC prompt, for every
          administrator account on this PC (a scheduled task, "Sovereign AI"). It can't start for standard accounts.
        </span>
      </label>
      {g.autostart.otherCopy && g.autostart.command && (
        <p className="muted small">
          Sign-in start opens another copy of Sovereign: <code>{g.autostart.command}</code>
        </p>
      )}

      <fieldset className="gpu-modes" disabled={busy}>
        <legend>GPU for Sovereign's window</legend>
        {MODES.map((m) => (
          <label key={m.id} className="check-row">
            <input
              type="radio"
              name="gpu-mode"
              value={m.id}
              checked={g.mode === m.id}
              onChange={() => void apply(() => api.setGraphicsMode(m.id))}
            />
            <span>{m.label}</span>
          </label>
        ))}
      </fieldset>
      <p className="muted small">{describe(g.mode, g)}</p>
      {g.userGpuPreference && (
        <p className="muted small">
          Windows graphics preference: <code>{g.userGpuPreference}</code>
        </p>
      )}
      {g.restartRequired && (
        <div className="restart-note">
          <span>Restart Sovereign to apply the new GPU setting.</span>
          <button className="primary" onClick={() => void api.restartApp()}>
            Restart now
          </button>
        </div>
      )}
      {error && <p className="error-text">{error}</p>}
    </section>
  );
}
