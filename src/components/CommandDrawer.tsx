import { useEffect, useRef, useState, type ReactNode } from "react";
import { STATUS_LABEL, api, type AuditEntry, type Proposal, type ProposalStatus, type RunOutcome } from "../lib/api";
import { ago } from "../lib/format";
import type { ConsoleLine } from "../App";
import { OutputLines, PowerShellCode } from "./Code";

interface Props {
  proposals: Proposal[];
  outputs: Record<string, ConsoleLine[]>;
  focusId: string | null;
  onClose: () => void;
  onClearOutput: (runId: string) => void;
  /** Contents of the System tab. */
  system: ReactNode;
}

type Tab = "ai" | "console" | "audit" | "system";

interface ManualRun {
  id: string;
  command: string;
  outcome: RunOutcome | null;
  error: string | null;
}

export function CommandDrawer({ proposals, outputs, focusId, onClose, onClearOutput, system }: Props) {
  const [tab, setTab] = useState<Tab>("ai");
  const pending = proposals.filter((p) => p.status === "awaitingApproval").length;

  useEffect(() => {
    if (focusId) setTab("ai");
  }, [focusId]);

  return (
    <aside className="drawer" aria-label="Command execution">
      <div className="drawer-head">
        <div className="tabs" role="tablist">
          <button role="tab" aria-selected={tab === "ai"} className={tab === "ai" ? "on" : ""} onClick={() => setTab("ai")}>
            AI commands
            {pending > 0 && <span className="count warn">{pending}</span>}
          </button>
          <button
            role="tab"
            aria-selected={tab === "console"}
            className={tab === "console" ? "on" : ""}
            onClick={() => setTab("console")}
          >
            Console
          </button>
          <button
            role="tab"
            aria-selected={tab === "audit"}
            className={tab === "audit" ? "on" : ""}
            onClick={() => setTab("audit")}
          >
            Audit log
          </button>
          <button
            role="tab"
            aria-selected={tab === "system"}
            className={`sys-tab${tab === "system" ? " on" : ""}`}
            title="System settings, theme and live telemetry"
            onClick={() => setTab("system")}
          >
            <span aria-hidden>⚙</span> System
          </button>
        </div>
        <button className="icon-btn" title="Hide drawer" aria-label="Hide drawer" onClick={onClose}>
          ✕
        </button>
      </div>
      {tab === "ai" && <ProposalList proposals={proposals} outputs={outputs} focusId={focusId} />}
      {tab === "console" && <ManualConsole outputs={outputs} onClearOutput={onClearOutput} />}
      {tab === "audit" && <AuditLog />}
      {tab === "system" && system}
    </aside>
  );
}

function ProposalList({ proposals, outputs, focusId }: Pick<Props, "proposals" | "outputs" | "focusId">) {
  const focused = useRef<HTMLDivElement>(null);
  // Block body on purpose: Chromium's scrollIntoView returns a Promise, and an effect
  // that returns anything but a cleanup function crashes React on unmount.
  useEffect(() => {
    focused.current?.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }, [focusId]);

  if (proposals.length === 0) {
    return (
      <div className="drawer-empty">
        Commands the AI proposes appear here with their safety check, approval buttons and live output.
      </div>
    );
  }
  return (
    <div className="drawer-body">
      {[...proposals].reverse().map((p) => (
        <div key={p.id} ref={p.id === focusId ? focused : undefined}>
          <ProposalCard p={p} lines={outputs[p.id] ?? []} focused={p.id === focusId} />
        </div>
      ))}
    </div>
  );
}

function ProposalCard({ p, lines, focused }: { p: Proposal; lines: ConsoleLine[]; focused: boolean }) {
  const [busy, setBusy] = useState(false);
  const decide = async (approved: boolean) => {
    setBusy(true);
    try {
      await api.resolveProposal(p.id, approved);
    } finally {
      setBusy(false);
    }
  };
  const live = p.status === "running" || p.status === "backingUp" || p.status === "analyzing";

  return (
    <div className={`card s-${p.status}${focused ? " focused" : ""}`}>
      <div className="card-head">
        <span className={`chip s-${p.status}`}>{STATUS_LABEL[p.status]}</span>
        {p.readOnly !== null && (
          <span className={`chip ${p.readOnly ? "ro" : "rw"}`}>{p.readOnly ? "read-only" : "changes system"}</span>
        )}
        {p.outcome && (
          <>
            <span className="chip time">{(p.outcome.durationMs / 1000).toFixed(1)}s</span>
            <span className="muted small">{p.outcome.cancelled ? "cancelled" : `exit ${p.outcome.exitCode ?? "?"}`}</span>
          </>
        )}
        {p.status === "running" && (
          <button className="link-btn" onClick={() => api.cancelRun(p.id)}>
            Cancel
          </button>
        )}
      </div>
      <pre className="card-cmd">
        <PowerShellCode text={p.command} />
      </pre>

      {p.reasons.length > 0 && (p.status === "awaitingApproval" || p.status === "blocked") && (
        <ul className="reasons">
          {p.reasons.map((r) => (
            <li key={r}>{r}</li>
          ))}
        </ul>
      )}

      {p.status === "awaitingApproval" && (
        <div className="approve-row">
          <span className="muted small">Runs elevated. Registry keys it names are backed up first.</span>
          <button className="ghost" disabled={busy} onClick={() => decide(false)}>
            Reject
          </button>
          <button className="primary" disabled={busy} onClick={() => decide(true)}>
            Approve &amp; run
          </button>
        </div>
      )}

      {p.notes.length > 0 && (
        <ul className="notes">
          {p.notes.map((n) => (
            <li key={n}>{n}</li>
          ))}
        </ul>
      )}

      {(lines.length > 0 || live) && (
        <div className="card-output">
          <OutputLines lines={lines} />
          {live && <div className="line running">{STATUS_LABEL[p.status]}…</div>}
        </div>
      )}
    </div>
  );
}

function ManualConsole({ outputs, onClearOutput }: { outputs: Record<string, ConsoleLine[]>; onClearOutput: (id: string) => void }) {
  const [command, setCommand] = useState("Get-CimInstance Win32_OperatingSystem | Select-Object Caption, Version");
  const [runs, setRuns] = useState<ManualRun[]>([]);
  const [active, setActive] = useState<string | null>(null);
  const out = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (out.current) out.current.scrollTop = out.current.scrollHeight;
  }, [outputs, runs]);

  const run = async () => {
    const script = command.trim();
    if (!script || active) return;
    const id = `manual-${crypto.randomUUID()}`;
    setActive(id);
    setRuns((r) => [...r, { id, command: script, outcome: null, error: null }]);
    try {
      const outcome = await api.runPowerShell(id, script);
      setRuns((r) => r.map((x) => (x.id === id ? { ...x, outcome } : x)));
    } catch (e) {
      setRuns((r) => r.map((x) => (x.id === id ? { ...x, error: String(e) } : x)));
    } finally {
      setActive(null);
    }
  };

  const clear = () => {
    runs.forEach((r) => onClearOutput(r.id));
    setRuns([]);
  };

  return (
    <div className="console">
      <p className="muted small console-note">
        Commands you type here run elevated immediately. They are yours, so the AI safety tier does not apply.
      </p>
      <div className="console-out" ref={out}>
        {runs.length === 0 && <span className="muted">Output streams here line by line.</span>}
        {runs.map((r) => (
          <div key={r.id}>
            <div className="line command">
              <span className="prompt">PS&gt;</span> <PowerShellCode text={r.command} />
            </div>
            <OutputLines lines={outputs[r.id] ?? []} />
            {r.outcome && (
              <div className={`line ${r.outcome.success ? "meta" : "error"}`}>
                ■ {r.outcome.cancelled ? "cancelled" : `exit code ${r.outcome.exitCode ?? "?"}`} ·{" "}
                {(r.outcome.durationMs / 1000).toFixed(2)}s
              </div>
            )}
            {r.error && <div className="line error">■ {r.error}</div>}
          </div>
        ))}
        {active && <div className="line running">running…</div>}
      </div>
      <textarea
        className="editor"
        rows={3}
        spellCheck={false}
        value={command}
        onChange={(e) => setCommand(e.currentTarget.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
            e.preventDefault();
            run();
          }
        }}
        placeholder="PowerShell command… (Ctrl + Enter)"
      />
      <div className="console-actions">
        <button className="ghost" onClick={clear} disabled={runs.length === 0 || active !== null}>
          Clear
        </button>
        {active ? (
          <button className="danger" onClick={() => api.cancelRun(active)}>
            Cancel
          </button>
        ) : (
          <button className="primary" onClick={run} disabled={!command.trim()} title="Runs elevated now (Ctrl + Enter)">
            Execute
          </button>
        )}
      </div>
    </div>
  );
}

const sourceLabel = (s: string) => (s === "console" ? "Console" : s.startsWith("chat:") ? "AI" : s);

/** Every command that went through the safety gate or the console, newest first. */
function AuditLog() {
  const [entries, setEntries] = useState<AuditEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = () => {
    api
      .auditList(300)
      .then((e) => {
        setEntries(e);
        setError(null);
      })
      .catch((e) => setError(String(e)));
  };
  useEffect(() => {
    load();
  }, []);

  return (
    <div className="drawer-body audit">
      <div className="audit-head">
        <span className="muted small">
          Saved in sovereign.db: every AI command (run, blocked, rejected or expired) and every console command.
        </span>
        <button className="link-btn" onClick={load}>
          Refresh
        </button>
      </div>
      {error && <p className="error-text">{error}</p>}
      {entries && entries.length === 0 && <div className="drawer-empty">No commands yet.</div>}
      {entries?.map((e) => (
        <div key={e.id} className="audit-row">
          <div className="card-head">
            <span className={`chip s-${e.status}`}>{STATUS_LABEL[e.status as ProposalStatus] ?? e.status}</span>
            <span className="chip">{sourceLabel(e.source)}</span>
            {e.readOnly !== null && (
              <span className={`chip ${e.readOnly ? "ro" : "rw"}`}>{e.readOnly ? "read-only" : "changes system"}</span>
            )}
            <span className="muted small" title={new Date(e.ts).toLocaleString()}>
              {ago(e.ts)}
              {e.exitCode !== null ? ` · exit ${e.exitCode}` : ""}
              {e.durationMs !== null ? ` · ${(e.durationMs / 1000).toFixed(1)}s` : ""}
            </span>
          </div>
          <pre className="card-cmd">
            <PowerShellCode text={e.command} />
          </pre>
          {e.notes.length > 0 && (
            <ul className="notes">
              {e.notes.map((n) => (
                <li key={n}>{n}</li>
              ))}
            </ul>
          )}
        </div>
      ))}
    </div>
  );
}
