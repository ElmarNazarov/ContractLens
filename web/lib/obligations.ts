// Obligations dashboard model (spec §3: status by theorem/scope, model checking limits and
// assumptions, unsupported fragment). A PROVED row whose proof depends on a narrowing of
// the legal domain is never shown in plain green.

export const STATUSES = ["PROVED", "COUNTEREXAMPLE", "UNKNOWN", "NOT_APPLICABLE", "INVALID_DOMAIN"] as const;
export const KINDS = ["domain_sat", "totality", "target_validity", "collision", "invariant", "relation", "roundtrip_left", "roundtrip_right", "inverse_totality", "lens_get_put", "lens_put_get"];
export const PROFILE_FIELDS = ["maxVectorItems", "timeoutMs", "memoryMb", "maxObligations", "totalBudgetMs"] as const;

type Json = Record<string, any>;

export interface RowView {
  /** i18n key of the status label. */
  statusKey: string;
  /** CSS class of the status text. */
  className: string;
  narrowed: string[];
  overApproximated: string[];
  /** The row carries a proof-scope marker. */
  scoped: boolean;
  /** Stage of a multi-hop composition the obligation belongs to, if any. */
  stage: number | null;
}

export function stageOf(id: string): number | null {
  const m = /@stage(\d+)/.exec(id);
  return m ? Number(m[1]) : null;
}

export function rowView(r: Json): RowView {
  const narrowed: string[] = Array.isArray(r.narrowed) ? r.narrowed : [];
  const overApproximated: string[] = Array.isArray(r.overApproximated) ? r.overApproximated : [];
  const status = String(r.status ?? "UNKNOWN");
  const known = (STATUSES as readonly string[]).includes(status);
  let statusKey = known ? `status.${status}` : "status.UNKNOWN";
  let className = known ? `t-${status}` : "t-UNKNOWN";
  // A proof over a narrowed domain holds only for that subset: amber, not green.
  if (status === "PROVED" && narrowed.length > 0) {
    statusKey = "status.PROVED_SCOPED";
    className = "t-PROVED-scoped";
  }
  return { statusKey, className, narrowed, overApproximated, scoped: narrowed.length + overApproximated.length > 0, stage: stageOf(String(r.id ?? "")) };
}

export interface Group {
  kind: string;
  results: Json[];
  counts: Record<string, number>;
}

/** Results grouped by theorem (obligation kind), in plan order. */
export function groupByKind(results: Json[]): Group[] {
  const groups = new Map<string, Group>();
  for (const r of results) {
    const kind = String(r.kind ?? String(r.id ?? "").split(/[:@]/)[0]);
    let g = groups.get(kind);
    if (!g) {
      g = { kind, results: [], counts: {} };
      groups.set(kind, g);
    }
    g.results.push(r);
    g.counts[r.status] = (g.counts[r.status] ?? 0) + 1;
  }
  return [...groups.values()];
}

export interface Counts {
  proved: number;
  counterexample: number;
  unknown: number;
  notApplicable: number;
  invalidDomain: number;
  testedPass: number;
  testedFail: number;
  /** PROVED results whose proof holds only within a narrowed scope. */
  provedScoped: number;
}

export function counts(results: Json[]): Counts {
  const c: Counts = { proved: 0, counterexample: 0, unknown: 0, notApplicable: 0, invalidDomain: 0, testedPass: 0, testedFail: 0, provedScoped: 0 };
  for (const r of results) {
    switch (r.status) {
      case "PROVED":
        if (Array.isArray(r.narrowed) && r.narrowed.length) c.provedScoped++;
        else c.proved++;
        break;
      case "COUNTEREXAMPLE": c.counterexample++; break;
      case "NOT_APPLICABLE": c.notApplicable++; break;
      case "INVALID_DOMAIN": c.invalidDomain++; break;
      default: c.unknown++;
    }
    if (r.empirical?.status === "TESTED_PASS") c.testedPass++;
    if (r.empirical?.status === "TESTED_FAIL") c.testedFail++;
  }
  return c;
}

/** Profile bounds that differ from the server default (user-selected, not universal). */
export function customBounds(profile: Json | undefined, def: Json | undefined): string[] {
  if (!profile || !def) return [];
  return PROFILE_FIELDS.filter((f) => profile[f] !== undefined && def[f] !== undefined && profile[f] !== def[f]);
}
