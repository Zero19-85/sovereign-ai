import { useEffect, useState } from "react";
import { api, type SelfTestReport } from "../lib/api";

export function SelfTestDialog({ onClose }: { onClose: () => void }) {
  const [report, setReport] = useState<SelfTestReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [running, setRunning] = useState(false);

  const run = () => {
    setRunning(true);
    setError(null);
    api
      .selfTest()
      .then(setReport)
      .catch((e) => setError(String(e)))
      .finally(() => setRunning(false));
  };

  useEffect(run, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  return (
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal" role="dialog" aria-modal="true" aria-label="Self-test">
        <h2>Self-test</h2>
        <p className="muted small">
          Non-destructive: checks elevation, the PowerShell engine, the safety tier gates (commands are only
          parsed, never run), DPAPI key encryption and provider detection.
        </p>
        {running && <p className="muted">Running checks…</p>}
        {error && <p className="error-text">{error}</p>}
        {report && !running && (
          <>
            <div className={`selftest-summary ${report.passed ? "ok" : "bad"}`}>
              {report.passed ? "All checks passed" : "Some checks failed"} ·{" "}
              {(report.durationMs / 1000).toFixed(1)}s
            </div>
            <ul className="selftest-list">
              {report.checks.map((c) => (
                <li key={c.name} className={c.passed ? "ok" : "bad"}>
                  <span className="selftest-mark" aria-label={c.passed ? "passed" : "failed"}>
                    {c.passed ? "✓" : "✕"}
                  </span>
                  <div>
                    <div className="selftest-name">{c.name}</div>
                    <div className="muted small">{c.detail}</div>
                  </div>
                </li>
              ))}
            </ul>
          </>
        )}
        <div className="modal-actions">
          <button className="ghost" onClick={run} disabled={running}>
            Run again
          </button>
          <button className="primary" onClick={onClose}>
            Close
          </button>
        </div>
      </div>
    </div>
  );
}
