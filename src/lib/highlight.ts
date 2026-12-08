// A small PowerShell tokenizer for syntax colors. It only splits text into typed pieces;
// rendering builds React elements from them (never innerHTML), so it is safe on model output.

export type TokenKind = "comment" | "string" | "variable" | "type" | "param" | "operator" | "cmdlet" | "number" | "keyword" | "punct" | "plain";

export interface Token {
  kind: TokenKind;
  text: string;
}

const KEYWORDS =
  "if|elseif|else|foreach|for|while|do|until|switch|function|filter|param|return|try|catch|finally|throw|trap|begin|process|end|break|continue|exit|in";

const OPERATORS = new Set(
  "eq ne gt ge lt le like notlike match notmatch contains notcontains in notin replace and or not xor is isnot as f split join band bor bxor bnot shl shr ceq cne clike cmatch ieq ine"
    .split(" ")
    .map((o) => `-${o}`),
);

// Order matters: the first group that matches at a position wins.
const PATTERN = new RegExp(
  [
    String.raw`(<#[\s\S]*?(?:#>|$)|#[^\n]*)`, // 1 comment
    String.raw`('(?:[^']|'')*'?|"(?:[^"\x60]|\x60[\s\S])*"?|@'[\s\S]*?'@|@"[\s\S]*?"@)`, // 2 string
    String.raw`(\$(?:\{[^}]*\}|[\w:]+|[$?^_]))`, // 3 variable
    String.raw`(\[[A-Za-z][\w.]*(?:\[\])?\])`, // 4 type literal, e.g. [int] or [System.IO.Path]
    String.raw`((?<![\w$.\-])-[A-Za-z][\w]*)`, // 5 parameter or -operator
    String.raw`(\b[A-Za-z]+-[A-Za-z][\w]*)`, // 6 Verb-Noun cmdlet
    String.raw`(\b\d+(?:\.\d+)?(?:[kmgtp]b)?\b)`, // 7 number, with PowerShell size suffixes
    String.raw`(\b(?:${KEYWORDS})\b)`, // 8 keyword
    String.raw`(\|\||&&|[|;=(){}@,])`, // 9 punctuation
  ].join("|"),
  "gi",
);

const KINDS: TokenKind[] = ["comment", "string", "variable", "type", "param", "cmdlet", "number", "keyword", "punct"];

export function tokenizePowerShell(source: string): Token[] {
  const out: Token[] = [];
  let last = 0;
  PATTERN.lastIndex = 0;
  for (let m = PATTERN.exec(source); m; m = PATTERN.exec(source)) {
    if (m[0] === "") {
      PATTERN.lastIndex++;
      continue;
    }
    if (m.index > last) out.push({ kind: "plain", text: source.slice(last, m.index) });
    const group = m.findIndex((g, i) => i > 0 && g !== undefined);
    let kind = KINDS[group - 1] ?? "plain";
    if (kind === "param" && OPERATORS.has(m[0].toLowerCase())) kind = "operator";
    out.push({ kind, text: m[0] });
    last = m.index + m[0].length;
  }
  if (last < source.length) out.push({ kind: "plain", text: source.slice(last) });
  return out;
}

const POWERSHELL_LANGS = new Set(["powershell", "ps", "ps1", "pwsh", "posh", "sovereign-exec"]);

export const isPowerShell = (lang: string) => POWERSHELL_LANGS.has(lang.toLowerCase());

export type LineRole = "th" | "rule" | "tr" | null;

const RULE = /^\s*-{3,}(?:\s+-{3,})*\s*$/;

/**
 * Finds the tables PowerShell prints (Format-Table): the header, the "----  ----" rule under it,
 * and the rows down to the next blank line, so output tables keep their columns and get grid styling.
 */
export function tableRoles(lines: string[]): LineRole[] {
  const roles: LineRole[] = lines.map(() => null);
  let inTable = false;
  lines.forEach((l, i) => {
    if (RULE.test(l)) {
      roles[i] = "rule";
      if (i > 0 && lines[i - 1].trim() && roles[i - 1] === null) roles[i - 1] = "th";
      inTable = true;
    } else if (!l.trim()) {
      inTable = false;
    } else if (inTable) {
      roles[i] = "tr";
    }
  });
  return roles;
}
