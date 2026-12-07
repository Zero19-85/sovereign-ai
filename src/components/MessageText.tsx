// Renders assistant text with fenced code blocks and inline code. Built from React
// elements only (never innerHTML), so model output can never inject markup or script.
import { Fragment } from "react";

const EXEC_TAG = "sovereign-exec";

type Part = { kind: "text"; text: string } | { kind: "code"; lang: string; text: string; open: boolean };

function split(source: string): Part[] {
  const parts: Part[] = [];
  const lines = source.split("\n");
  let text: string[] = [];
  let code: { lang: string; lines: string[] } | null = null;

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
      if (text.length) parts.push({ kind: "text", text: text.join("\n") });
      text = [];
      code = { lang: fence[1].toLowerCase(), lines: [] };
    } else {
      text.push(line);
    }
  }
  if (code) parts.push({ kind: "code", lang: code.lang, text: code.lines.join("\n"), open: true });
  if (text.length) parts.push({ kind: "text", text: text.join("\n") });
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

export function MessageText({ text }: { text: string }) {
  return (
    <div className="msg-text">
      {split(text).map((part, i) =>
        part.kind === "text" ? (
          part.text.trim() ? (
            <p key={i}>
              <Inline text={part.text.replace(/^\n+|\n+$/g, "")} />
            </p>
          ) : null
        ) : (
          <div key={i} className={`code-block${part.lang === EXEC_TAG ? " exec" : ""}`}>
            <div className="code-head">
              {part.lang === EXEC_TAG
                ? part.open
                  ? "Command (writing…)"
                  : "Command · runs through the safety gate"
                : part.lang || "code"}
            </div>
            <pre>{part.text}</pre>
          </div>
        ),
      )}
    </div>
  );
}
