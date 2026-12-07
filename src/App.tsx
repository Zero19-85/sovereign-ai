import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import "./App.css";

// Mirrors src-tauri/src/sysadmin.rs
interface AdminStatus {
  isElevated: boolean;
  user: string;
  computer: string;
  pid: number;
}

interface OutputLine {
  runId: string;
  stream: "stdout" | "stderr";
  line: string;
}

interface RunOutcome {
  exitCode: number | null;
  success: boolean;
  cancelled: boolean;
  durationMs: number;
}

type ConsoleLine =
  | { kind: "stdout" | "stderr"; text: string }
  | { kind: "command" | "meta" | "error"; text: string };

const OUTPUT_EVENT = "sysadmin://output";
const MAX_LINES = 5000;

const PRESETS: { label: string; command: string }[] = [
  {
    label: "Elevation proof",
    command:
      "$id = [Security.Principal.WindowsIdentity]::GetCurrent()\n" +
      "$p = New-Object Security.Principal.WindowsPrincipal($id)\n" +
      '"User:  $($id.Name)"\n' +
      '"Admin: $($p.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator))"',
  },
  {
    label: "Live stream test",
    command: '1..5 | ForEach-Object { "tick $_ of 5"; Start-Sleep -Seconds 1 }',
  },
  {
    label: "Top processes",
    command:
      "Get-Process | Sort-Object CPU -Descending | Select-Object -First 10 Name, Id, CPU | Format-Table -AutoSize",
  },
  {
    label: "stderr test",
    command: 'Write-Output "to stdout"; Write-Error "to stderr"; exit 1',
  },
  { label: "Long run (cancel me)", command: "ping -n 30 127.0.0.1" },
];

function App() {
  const [status, setStatus] = useState<AdminStatus | null>(null);
  const [statusError, setStatusError] = useState<string | null>(null);
  const [command, setCommand] = useState(PRESETS[1].command);
  const [lines, setLines] = useState<ConsoleLine[]>([]);
  const [activeRun, setActiveRun] = useState<string | null>(null);

  const activeRunRef = useRef<string | null>(null);
  const pending = useRef<ConsoleLine[]>([]);
  const frame = useRef<number | null>(null);
  const outputEl = useRef<HTMLDivElement>(null);

  // Output can arrive faster than React should re-render; batch it per animation frame.
  const append = useCallback((...items: ConsoleLine[]) => {
    pending.current.push(...items);
    if (frame.current !== null) return;
    frame.current = requestAnimationFrame(() => {
      frame.current = null;
      const batch = pending.current;
      pending.current = [];
      setLines((prev) => {
        const next = prev.concat(batch);
        return next.length > MAX_LINES ? next.slice(next.length - MAX_LINES) : next;
      });
    });
  }, []);

  useEffect(() => {
    invoke<AdminStatus>("check_admin_status")
      .then(setStatus)
      .catch((e) => setStatusError(String(e)));

    const unlisten = listen<OutputLine>(OUTPUT_EVENT, ({ payload }) => {
      if (payload.runId === activeRunRef.current) {
        append({ kind: payload.stream, text: payload.line });
      }
    });
    return () => {
      unlisten.then((off) => off());
    };
  }, [append]);

  useEffect(() => {
    const el = outputEl.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [lines]);

  async function run() {
    const script = command.trim();
    if (!script || activeRun) return;

    const runId = crypto.randomUUID();
    activeRunRef.current = runId;
    setActiveRun(runId);
    append({ kind: "command", text: script });

    try {
      const outcome = await invoke<RunOutcome>("run_powershell_stream", {
        runId,
        command: script,
      });
      const secs = (outcome.durationMs / 1000).toFixed(2);
      append({
        kind: outcome.success ? "meta" : "error",
        text: outcome.cancelled
          ? `■ cancelled after ${secs}s`
          : `■ exit code ${outcome.exitCode ?? "?"} · ${secs}s`,
      });
    } catch (e) {
      append({ kind: "error", text: `■ ${String(e)}` });
    } finally {
      activeRunRef.current = null;
      setActiveRun(null);
    }
  }

  async function cancel() {
    if (activeRun) await invoke<boolean>("cancel_powershell", { runId: activeRun });
  }

  const elevated = status?.isElevated === true;

  return (
    <main className="shell">
      <header className="topbar">
        <div>
          <h1>Sovereign AI</h1>
          <p className="subtitle">Phase 1 verification · elevation &amp; PowerShell engine</p>
        </div>
        <div
          className={`badge ${status === null ? "pending" : elevated ? "ok" : "bad"}`}
          role="status"
        >
          <span className="dot" />
          {status === null
            ? statusError
              ? "STATUS CHECK FAILED"
              : "CHECKING…"
            : elevated
              ? "ADMINISTRATOR ACTIVE"
              : "NOT ELEVATED"}
        </div>
      </header>

      <section className="facts">
        <Fact label="Token" value={status ? (elevated ? "Elevated" : "Limited") : "—"} />
        <Fact label="User" value={status ? `${status.computer}\\${status.user}` : "—"} />
        <Fact label="Process ID" value={status ? String(status.pid) : "—"} />
        <Fact label="Event channel" value={OUTPUT_EVENT} mono />
      </section>
      {statusError && <p className="warn">check_admin_status failed: {statusError}</p>}
      {status && !elevated && (
        <p className="warn">
          This process is not elevated. Launch from an Administrator terminal, or build the
          app so the requireAdministrator manifest triggers UAC.
        </p>
      )}

      <section className="panel">
        <div className="presets">
          {PRESETS.map((p) => (
            <button
              key={p.label}
              className="chip"
              disabled={activeRun !== null}
              onClick={() => setCommand(p.command)}
            >
              {p.label}
            </button>
          ))}
        </div>

        <textarea
          className="editor"
          value={command}
          spellCheck={false}
          rows={4}
          onChange={(e) => setCommand(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
              e.preventDefault();
              run();
            }
          }}
          placeholder="PowerShell command…"
        />

        <div className="actions">
          <span className="hint">Ctrl + Enter to run · runs elevated, no confirmation (Tier 1 test screen)</span>
          <button className="ghost" onClick={() => setLines([])} disabled={lines.length === 0}>
            Clear
          </button>
          {activeRun ? (
            <button className="danger" onClick={cancel}>
              Cancel
            </button>
          ) : (
            <button className="primary" onClick={run} disabled={!command.trim()}>
              Run
            </button>
          )}
        </div>

        <div className="output" ref={outputEl} aria-live="polite">
          {lines.length === 0 ? (
            <span className="placeholder">Output streams here line by line.</span>
          ) : (
            lines.map((l, i) => (
              <div key={i} className={`line ${l.kind}`}>
                {l.kind === "command" ? `PS> ${l.text}` : l.text || " "}
              </div>
            ))
          )}
          {activeRun && <div className="line running">running…</div>}
        </div>
      </section>
    </main>
  );
}

function Fact({ label, value, mono }: { label: string; value: string; mono?: boolean }) {
  return (
    <div className="fact">
      <span className="fact-label">{label}</span>
      <span className={`fact-value${mono ? " mono" : ""}`}>{value}</span>
    </div>
  );
}

export default App;
