// Renders assistant text with fenced code blocks, inline code and markdown tables. Built from
// React elements only (never innerHTML), so model output can never inject markup or script.
import { Fragment } from "react";
import { isPowerShell } from "../lib/highlight";
import { PowerShellCode } from "./Code";

const EXEC_TAG = "sovereign-exec";

type Align = "left" | "center" | "right" | null;

type Part =
  | { kind: "text"; text: string }
  | { kind: "code"; lang: string; text: string; open: boolean }
  | { kind: "table"; head: string[]; align: Align[]; rows: string[][] };

const cells = (row: string) =>
  row
    .trim()
    .replace(/^\|/, "")
    .replace(/(?<!\\)\|$/, "")
    .split(/(?<!\\)\|/)
    .map((c) => c.trim().replace(/\\\|/g, "|"));

const isRow = (line: string) => /^\s*\|.*\|\s*$/.test(line);
const isDivider = (line: string) => /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/.test(line);

function alignOf(spec: string): Align {
  const s = spec.trim();
  if (s.startsWith(":") && s.endsWith(":")) return "center";
  if (s.endsWith(":")) return "right";
  if (s.startsWith(":")) return "left";
  return null;
}

/** Splits plain text into paragraphs and GitHub-style tables (header, divider, rows). */
function splitTables(text: string): Part[] {
  const lines = text.split("\n");
  const parts: Part[] = [];
  let buf: string[] = [];
  const flush = () => {
    if (buf.length) parts.push({ kind: "text", text: buf.join("\n") });
    buf = [];
  };
  for (let i = 0; i < lines.length; i++) {
    if (isRow(lines[i]) && i + 1 < lines.length && isDivider(lines[i + 1])) {
      const head = cells(lines[i]);
      const align = cells(lines[i + 1]).map(alignOf);
      const rows: string[][] = [];
      let j = i + 2;
      for (; j < lines.length && isRow(lines[j]); j++) rows.push(cells(lines[j]));
      flush();
      parts.push({ kind: "table", head, align, rows });
      i = j - 1;
    } else {
      buf.push(lines[i]);
    }
  }
  flush();
  return parts;
}

function split(source: string): Part[] {
  const parts: Part[] = [];
  const lines = source.split("\n");
  let text: string[] = [];
  let code: { lang: string; lines: string[] } | null = null;
  const flushText = () => {
    if (text.length) parts.push(...splitTables(text.join("\n")));
    text = [];
  };

  for (const line of lines) {
    const fence = line.trim().match(/^```\s*([\w-]*)\s*$/);
    if (code) {
      if (fence && fence[1] === "") {
        parts.push({ kind: "code", lang: code.lang, text: code.lines.join("\n"), open: false });
        code = null;
      } else {
        code.lines.push(line);
      }
    } else if (fence) {
      flushText();
      code = { lang: fence[1].toLowerCase(), lines: [] };
    } else {
      text.push(line);
    }
  }
  if (code) parts.push({ kind: "code", lang: code.lang, text: code.lines.join("\n"), open: true });
  flushText();
  return parts;
}

function Inline({ text }: { text: string }) {
  const pieces = text.split(/(`[^`\n]+`|\*\*[^*\n]+\*\*)/g);
  return (
    <>
      {pieces.map((p, i) =>
        p.startsWith("`") && p.endsWith("`") && p.length > 2 ? (
          <code key={i}>{p.slice(1, -1)}</code>
        ) : p.startsWith("**") && p.endsWith("**") && p.length > 4 ? (
          <strong key={i}>{p.slice(2, -2)}</strong>
        ) : (
          <Fragment key={i}>{p}</Fragment>
        ),
      )}
    </>
  );
}

const alignClass = (a: Align) => (a ? `al-${a}` : undefined);

function Table({ head, align, rows }: { head: string[]; align: Align[]; rows: string[][] }) {
  return (
    <div className="md-table-wrap">
      <table className="md-table">
        <thead>
          <tr>
            {head.map((h, i) => (
              <th key={i} className={alignClass(align[i])}>
                <Inline text={h} />
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {rows.map((r, ri) => (
            <tr key={ri}>
              {head.map((_, ci) => (
                <td key={ci} className={alignClass(align[ci])}>
                  <Inline text={r[ci] ?? ""} />
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

export function MessageText({ text }: { text: string }) {
  return (
    <div className="msg-text">
      {split(text).map((part, i) => {
        if (part.kind === "table") return <Table key={i} head={part.head} align={part.align} rows={part.rows} />;
        if (part.kind === "text") {
          return part.text.trim() ? (
            <p key={i}>
              <Inline text={part.text.replace(/^\n+|\n+$/g, "")} />
            </p>
          ) : null;
        }
        const exec = part.lang === EXEC_TAG;
        return (
          <div key={i} className={`code-block${exec ? " exec" : ""}`}>
            <div className="code-head">
              {exec ? (part.open ? "Command (writing…)" : "Command · runs through the safety gate") : part.lang || "code"}
            </div>
            <pre>{isPowerShell(part.lang) ? <PowerShellCode text={part.text} /> : part.text}</pre>
          </div>
        );
      })}
    </div>
  );
}
