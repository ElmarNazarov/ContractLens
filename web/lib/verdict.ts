// What a verification job may be shown as. The recorded verdict is history and is never
// rewritten; a stale result (invalidated by a drift check, or proved by another verifier
// semantics, compiler or solver) and a verified result that cannot gate compilation (a
// narrowed proof profile) are shown in amber, never in the green of a current proof
// (spec §3 "no proof green when unknown", CL-NFR-17).
//
// The server reports `stale`, `staleReason` and `gate` on jobs. Older servers do not: then
// the same rules are applied here from `staleAt`/`staleReason` and the report's toolchain.

export interface Toolchain {
  semantics?: string;
  compiler?: string;
  solver?: { name?: string; version?: string } | null;
}

export interface VerdictContext {
  /** GET /v1/toolchains of the server that would use the result. */
  toolchain?: Toolchain | null;
  /** `defaultProfile.maxVectorItems` from GET /v1/capabilities. */
  defaultMaxVectorItems?: number;
}

export type VerdictKind =
  | "verified" | "rejected" | "inconclusive" | "stale" | "not-gate-eligible"
  | "queued" | "running" | "succeeded" | "failed" | "cancelled" | "unknown";

export interface VerdictView {
  kind: VerdictKind;
  /** CSS class; `v-verified` (green) only for a current, gate-eligible proof. */
  className: string;
  /** i18n key of the label. */
  labelKey: string;
  /** Free-text reason from the server, if any. */
  reason?: string | null;
  /** i18n key (with `reasonVars`) of a reason derived in the browser. */
  reasonKey?: string;
  reasonVars?: Record<string, string>;
  /** The verdict the job recorded, when it is shown as something else. */
  recorded?: string;
}

type Json = Record<string, any>;

const VERDICTS = new Set(["verified", "rejected", "inconclusive"]);
const STATE_CLASS: Record<string, string> = { queued: "v-pending", running: "v-pending", succeeded: "v-pending", failed: "v-failed", cancelled: "v-neutral" };

const str = (v: unknown) => (v === undefined || v === null ? "" : typeof v === "string" ? v : JSON.stringify(v));

/** Why the job's result no longer stands, or null. */
export function staleness(job: Json, ctx: VerdictContext = {}): { reason?: string | null; reasonKey?: string; reasonVars?: Record<string, string> } | null {
  if ("stale" in job && job.stale !== undefined && job.stale !== null) {
    if (job.stale === false) return null;
    return { reason: typeof job.stale === "string" ? job.stale : (job.staleReason ?? null) };
  }
  if (job.staleAt !== undefined && job.staleAt !== null) return { reason: job.staleReason ?? null, reasonKey: job.staleReason ? undefined : "stale.invalidated" };
  const r = job.result?.report;
  const tc = ctx.toolchain;
  if (!r || !tc) return null;
  if (tc.semantics && r.semantics !== undefined && r.semantics !== tc.semantics) {
    return { reasonKey: "stale.semantics", reasonVars: { used: str(r.semantics), current: tc.semantics } };
  }
  if (tc.compiler && r.compiler !== undefined && r.compiler !== tc.compiler) {
    return { reasonKey: "stale.compiler", reasonVars: { used: str(r.compiler), current: tc.compiler } };
  }
  const s = tc.solver;
  if (s && r.solver && typeof r.solver === "object" && (r.solver.name !== s.name || r.solver.version !== s.version)) {
    return { reasonKey: "stale.solver", reasonVars: { used: `${str(r.solver.name)} ${str(r.solver.version)}`, current: `${str(s.name)} ${str(s.version)}` } };
  }
  return null;
}

/** Whether a verified, current job may gate compilation and bundle export. */
export function gate(job: Json, ctx: VerdictContext = {}): { eligible: boolean; reason?: string | null; reasonKey?: string; reasonVars?: Record<string, string> } {
  if (job.gate && typeof job.gate === "object" && typeof job.gate.eligible === "boolean") {
    return { eligible: job.gate.eligible, reason: job.gate.reason ?? null };
  }
  const used = job.result?.report?.profile?.maxVectorItems ?? job.input?.profile?.maxVectorItems;
  const def = ctx.defaultMaxVectorItems ?? 8;
  if (typeof used === "number" && used < def) {
    return { eligible: false, reasonKey: "gate.vectorBound", reasonVars: { used: String(used), default: String(def) } };
  }
  return { eligible: true };
}

export function displayVerdict(job: Json, ctx: VerdictContext = {}): VerdictView {
  // Full job documents carry `result.verdict`; version job listings carry `verdict`.
  const verdict: unknown = job?.result?.verdict ?? job?.verdict;
  if (typeof verdict !== "string" || verdict === "") {
    const state = typeof job?.state === "string" ? job.state : "unknown";
    const kind = (state in STATE_CLASS ? state : "unknown") as VerdictKind;
    return { kind, className: STATE_CLASS[state] ?? "v-neutral", labelKey: `jobState.${kind}` };
  }
  const st = staleness(job, ctx);
  if (st) return { kind: "stale", className: "v-stale", labelKey: "verdict.stale", recorded: verdict, ...st };
  if (!VERDICTS.has(verdict)) return { kind: "unknown", className: "v-inconclusive", labelKey: "verdict.unknown", recorded: verdict };
  if (verdict === "verified") {
    const g = gate(job, ctx);
    if (!g.eligible) {
      return { kind: "not-gate-eligible", className: "v-limited", labelKey: "verdict.notGateEligible", recorded: verdict, reason: g.reason, reasonKey: g.reasonKey, reasonVars: g.reasonVars };
    }
  }
  return { kind: verdict as VerdictKind, className: `v-${verdict}`, labelKey: `verdict.${verdict}` };
}

/** True when one of the version's verification jobs is shown as a current verified proof. */
export function versionGate(jobs: Json[], ctx: VerdictContext = {}): boolean {
  return jobs.some((j) => j.kind === "verification" && displayVerdict(j, ctx).kind === "verified");
}
