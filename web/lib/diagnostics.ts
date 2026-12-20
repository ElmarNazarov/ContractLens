// Diagnostics of the DSL editor (spec §3 "DSL editor with syntax, source locations,
// diagnostics"; CL-NFR-19 "readable span"). Spans are 1-based lines and columns counted in
// Unicode scalar values (the server's YAML front-end); editor offsets are UTF-16 units.

export interface Span { line: number; col: number }
export interface Diag { code: string; message: string; path?: string; severity?: string; span?: Span | null }

export const SEVERITIES = ["error", "warning", "info"] as const;
export type Severity = (typeof SEVERITIES)[number];

export const severityOf = (d: Diag): Severity => ((SEVERITIES as readonly string[]).includes(d.severity ?? "") ? (d.severity as Severity) : "error");

/** Errors first, then warnings, then infos; by position within a severity. */
export function sortDiagnostics<T extends Diag>(ds: T[]): T[] {
  const rank = (d: Diag) => SEVERITIES.indexOf(severityOf(d));
  return ds
    .map((d, i) => ({ d, i }))
    .sort((a, b) => rank(a.d) - rank(b.d) || (a.d.span?.line ?? Infinity) - (b.d.span?.line ?? Infinity) || (a.d.span?.col ?? 0) - (b.d.span?.col ?? 0) || a.i - b.i)
    .map((x) => x.d);
}

/** `errors` blocks approval; `notes` (warnings or infos) is never shown as a plain pass. */
export function checkState(ds: Diag[]): "errors" | "notes" | "ok" {
  if (ds.some((d) => severityOf(d) === "error")) return "errors";
  if (ds.length > 0) return "notes";
  return "ok";
}

/** UTF-16 offset of a 1-based line/column (columns in code points), clamped to the text. */
export function offsetOf(text: string, line: number, col: number): number {
  let off = 0;
  for (let l = 1; l < line; l++) {
    const nl = text.indexOf("\n", off);
    if (nl < 0) return text.length;
    off = nl + 1;
  }
  let end = text.indexOf("\n", off);
  if (end < 0) end = text.length;
  let i = off;
  for (let c = 1; c < col && i < end; c++) {
    const cp = text.codePointAt(i) ?? 0;
    i += cp > 0xffff ? 2 : 1;
  }
  return Math.min(i, end);
}

export interface LintRange { from: number; to: number; severity: Severity; message: string }

/** Editor ranges of the diagnostics that carry a span: from the span to the end of its token. */
export function lintRanges(text: string, ds: Diag[]): LintRange[] {
  const out: LintRange[] = [];
  for (const d of ds) {
    if (!d.span || !(d.span.line >= 1)) continue;
    const from = offsetOf(text, d.span.line, Math.max(1, d.span.col || 1));
    const tok = /^[^\s,{}[\]]+/.exec(text.slice(from, from + 200));
    const to = from + (tok ? tok[0].length : 0);
    out.push({ from, to, severity: severityOf(d), message: `${d.code}: ${d.message}` });
  }
  return out;
}
