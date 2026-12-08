import type { HardwareProfile, LiveMetrics } from "../lib/api";
import { deckActions, deckWorkflows, type Deck, type DeckWorkflow } from "../lib/decks";
import { bytes, percent } from "../lib/format";
import { DeckIcon } from "./Icons";

interface Props {
  deck: Deck;
  profile: HardwareProfile | null;
  live: LiveMetrics | null;
  hardwareError: string | null;
  busy: boolean;
  onAction: (prompt: string) => void;
  onWorkflow: (w: DeckWorkflow) => void;
  onRefresh: () => void;
}

export function DeckPanel({ deck, profile, live, hardwareError, busy, onAction, onWorkflow, onRefresh }: Props) {
  const actions = deckActions(deck.id, profile);
  const workflows = deckWorkflows(deck.id, profile);
  return (
    <section className="deck" aria-label={`${deck.name} deck`}>
      <header className="deck-head">
        <span className="deck-big">
          <DeckIcon id={deck.id} />
        </span>
        <div>
          <h2>{deck.name}</h2>
          <p className="muted">{deck.tagline}</p>
        </div>
      </header>

      <RigSummary profile={profile} live={live} error={hardwareError} onRefresh={onRefresh} />

      {workflows.map((w) => (
        <div key={w.id} className="deck-workflow">
          <div className="workflow-head">
            <div>
              <h3>{w.title}</h3>
              <p className="muted small">{w.detail}</p>
            </div>
            {w.alwaysConfirm && <span className="tier-hint t-confirm">Tier 2 · asks before every change</span>}
          </div>
          <ol className="workflow-steps">
            {w.steps.map((s) => (
              <li key={s}>{s}</li>
            ))}
          </ol>
          <button className="primary" disabled={busy} onClick={() => onWorkflow(w)}>
            Start: {w.title}
          </button>
        </div>
      ))}

      <h3 className="deck-sub">One-click checks for this PC</h3>
      <div className="deck-actions">
        {actions.map((a) => (
          <button key={a.title} className="deck-action" disabled={busy} onClick={() => onAction(a.prompt)}>
            <strong>{a.title}</strong>
            <span className="muted small">{a.detail}</span>
          </button>
        ))}
      </div>
      <p className="muted small deck-foot">
        Each check starts a new chat. Commands the AI proposes still follow your safety tier.
      </p>
    </section>
  );
}

function RigSummary({
  profile: p,
  live,
  error,
  onRefresh,
}: {
  profile: HardwareProfile | null;
  live: LiveMetrics | null;
  error: string | null;
  onRefresh: () => void;
}) {
  if (!p) {
    return (
      <div className="rig loading" aria-live="polite">
        {error ? <span className="error-text">Hardware probe failed: {error}</span> : <span className="muted">Probing hardware…</span>}
      </div>
    );
  }
  const memUsed = live?.memoryUsedBytes ?? 0;
  const memTotal = live?.memoryTotalBytes || p.memory.totalBytes;
  const volumes = live?.volumes ?? p.volumes;

  return (
    <div className="rig" aria-label="This PC">
      <div className="rig-card">
        <h4>CPU</h4>
        <div className="rig-main">{p.cpu.name || "Unknown CPU"}</div>
        <div className="muted small">
          {p.cpu.cores} cores · {p.cpu.threads} threads{p.cpu.maxClockMhz ? ` · ${(p.cpu.maxClockMhz / 1000).toFixed(1)} GHz` : ""}
        </div>
        {live && <Gauge label="Load" value={live.cpuPercent} text={`${Math.round(live.cpuPercent)}%`} />}
      </div>

      <div className="rig-card">
        <h4>{p.gpus.length > 1 ? "GPUs" : "GPU"}</h4>
        {p.gpus.length === 0 && <div className="muted">No GPU reported</div>}
        {p.gpus.map((g) => (
          <div key={`${g.name}-${g.vendorId}`} className="rig-line">
            <div className="rig-main">
              <span className={`vendor v-${g.vendor.toLowerCase()}`}>{g.vendor}</span> {g.name}
            </div>
            <div className="muted small">
              {g.integrated ? "Integrated" : `${bytes(g.dedicatedVramBytes)} VRAM`}
              {g.driverVersion ? ` · driver ${g.driverVersion}` : ""}
              {g.driverDate ? ` (${g.driverDate})` : ""}
            </div>
          </div>
        ))}
        {/* The busiest engine (3D, video encode…) across all GPUs, like Task Manager. */}
        {live && live.gpuPercent !== null && live.gpuPercent !== undefined && (
          <Gauge label="Load" value={live.gpuPercent} text={`${Math.round(live.gpuPercent)}%`} />
        )}
      </div>

      <div className="rig-card">
        <h4>Memory</h4>
        <div className="rig-main">{bytes(p.memory.totalBytes)}</div>
        <div className="muted small">
          {p.memory.modules ? `${p.memory.modules} module${p.memory.modules === 1 ? "" : "s"}` : ""}
          {p.memory.speedMhz ? ` · ${p.memory.speedMhz} MT/s` : ""}
        </div>
        {live && <Gauge label="In use" value={percent(memUsed, memTotal)} text={`${bytes(memUsed)} (${live.memoryLoadPercent}%)`} />}
      </div>

      <div className="rig-card wide">
        <h4>Storage</h4>
        {p.disks.map((d) => (
          <div key={d.number} className="rig-line">
            <div className="rig-main">
              <span className={`kind k-${d.kind.replace(/\s+/g, "-").toLowerCase()}`}>{d.kind}</span> {d.model}
            </div>
            <div className="muted small">
              {bytes(d.sizeBytes)} · {d.bus} · <span className={d.health === "Healthy" ? "ok-text" : "warn-text"}>{d.health}</span>
            </div>
          </div>
        ))}
        {volumes.map((v) => (
          <Gauge
            key={v.letter}
            label={`${v.letter} ${v.label || v.filesystem}`}
            value={percent(v.totalBytes - v.freeBytes, v.totalBytes)}
            text={`${bytes(v.freeBytes)} free of ${bytes(v.totalBytes)}`}
          />
        ))}
      </div>

      <div className="rig-foot muted small">
        {p.machine.manufacturer} {p.machine.model} · {p.os.caption} build {p.os.build}
        {p.errors.length > 0 && <span title={p.errors.join("\n")}> · partial probe</span>}
        <button className="link-btn" onClick={onRefresh}>
          Re-probe
        </button>
      </div>
    </div>
  );
}

function Gauge({ label, value, text }: { label: string; value: number; text: string }) {
  return (
    <div className="gauge">
      <span className="gauge-label">{label}</span>
      <meter min={0} max={100} low={70} high={90} optimum={0} value={Math.max(0, Math.min(100, value))} aria-label={label} />
      <span className="gauge-text">{text}</span>
    </div>
  );
}
