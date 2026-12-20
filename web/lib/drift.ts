// Drift check model (CL-FR-26, spec §8.5): changes ordered by severity, revisions that can be
// compared, and the proofs a check marked stale.
type Json = Record<string, any>;

/** Severity classes of a schema change, worst first (`Impact` in crates/import/src/drift.rs). */
export const IMPACTS = ["breaking", "narrowing", "widening", "reverify", "neutral"] as const;
export type Impact = (typeof IMPACTS)[number];

/** A class this UI does not know is treated as needing re-verification, never as harmless. */
export const impactOf = (c: Json): Impact => ((IMPACTS as readonly string[]).includes(c?.impact) ? c.impact : "reverify");

export const impactClass: Record<Impact, string> = {
  breaking: "t-COUNTEREXAMPLE", narrowing: "t-UNKNOWN", widening: "t-UNKNOWN", reverify: "t-UNKNOWN", neutral: "t-NOT_APPLICABLE",
};

/** Changes worst first; the server order is kept within a class. */
export function bySeverity(changes: Json[]): Json[] {
  return changes
    .map((c, i) => ({ c, i, rank: IMPACTS.indexOf(impactOf(c)) }))
    .sort((a, b) => a.rank - b.rank || a.i - b.i)
    .map((x) => x.c);
}

export function impactCounts(changes: Json[]): Array<{ impact: Impact; n: number }> {
  return IMPACTS.map((impact) => ({ impact, n: changes.filter((c) => impactOf(c) === impact).length })).filter((x) => x.n > 0);
}

/** Default comparison of a schema (revisions oldest first): the previous and the latest one. */
export function defaultPair(revisions: Json[]): { from: string; to: string } | null {
  return revisions.length < 2 ? null : { from: revisions[revisions.length - 2].id, to: revisions[revisions.length - 1].id };
}

export interface DriftTotals { mappings: number; breaking: number; staleJobs: number; staleBundles: number }

export function driftTotals(check: Json): DriftTotals {
  const a: Json[] = check?.affectedMappingVersions ?? [];
  const sum = (k: string) => a.reduce((n, v) => n + (Array.isArray(v[k]) ? v[k].length : 0), 0);
  return { mappings: a.length, breaking: a.filter((v) => v.status === "breaking").length, staleJobs: sum("staleJobs"), staleBundles: sum("staleBundles") };
}
