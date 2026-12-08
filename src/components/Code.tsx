import { Fragment, useMemo } from "react";
import { tableRoles, tokenizePowerShell } from "../lib/highlight";
import type { ConsoleLine } from "../App";

/** PowerShell with syntax colors. Plain text in, React spans out. */
export function PowerShellCode({ text }: { text: string }) {
  const tokens = useMemo(() => tokenizePowerShell(text), [text]);
  return (
    <>
      {tokens.map((t, i) =>
        t.kind === "plain" ? (
          <Fragment key={i}>{t.text}</Fragment>
        ) : (
          <span key={i} className={`tk-${t.kind}`}>
            {t.text}
          </span>
        ),
      )}
    </>
  );
}

/** Streamed command output: stderr in red, and PowerShell table headers on a grid. */
export function OutputLines({ lines }: { lines: ConsoleLine[] }) {
  const roles = useMemo(() => tableRoles(lines.map((l) => l.text)), [lines]);
  return (
    <>
      {lines.map((l, i) => (
        <div key={i} className={`line ${l.kind}${roles[i] ? ` ${roles[i]}` : ""}`}>
          {l.text || " "}
        </div>
      ))}
    </>
  );
}
