// Source-to-target field graph of a mapping version (spec §3 "side-by-side field graph").
// The edges come from the canonical mapping document the server parsed and type-checked (the
// `spec` of the mapping revision: the same operator tree the transform IR is compiled from),
// the rows from the two schema revisions the version is pinned to, and the state of a source
// field from the collision and relation obligations of one verification job. Only a current, unscoped
// PROVED obligation makes a field "preserved": anything else keeps a weaker state.
import { rowView } from "./obligations";
import { gate, staleness, type VerdictContext } from "./verdict";
import { shownWitnesses } from "./witness";

type Json = Record<string, any>;
export type Path = string[];

export const FIELD_STATES = ["preserved", "equivalent", "lossy", "unproved", "allowed", "retained", "used", "unmapped"] as const;
export type FieldState = (typeof FIELD_STATES)[number];

/** One read of a source value and the operators between it and the output, source first. */
export interface Read { path: Path; ops: string[] }
/** One written target path with everything it reads. */
export interface Write { path: Path; reads: Read[] }
export interface Leaf { path: Path; label: string; type: string; required: boolean; nullable: boolean; opaque: boolean }

export interface FieldObligation {
  id: string;
  /** Status class and label; `null` before any verification. */
  statusKey: string | null;
  className: string;
  reason: string | null;
  /** A replayed counterexample can be opened. */
  witness: boolean;
}

export interface SourceRow extends Leaf {
  state: FieldState;
  /** i18n key of why an obligation does not count as a current proof. */
  whyKey: string | null;
  targets: Array<{ label: string; ops: string[] }>;
  obligations: FieldObligation[];
}
export interface TargetRow extends Leaf {
  written: boolean;
  sources: string[];
}
export interface Edge { from: number; to: number; state: FieldState }
export interface FieldGraph {
  sources: SourceRow[];
  targets: TargetRow[];
  edges: Edge[];
  /** Obligations about the whole mapping (not about one field). */
  whole: FieldObligation[];
  /** More leaves than MAX_LEAVES: the rest are not listed. */
  truncated: boolean;
}

export const MAX_LEAVES = 2000;
const MAX_DEPTH = 16;

const split = (p: unknown): Path => String(p ?? "").split(".").filter((s) => s !== "");
export const label = (p: Path): string => p.reduce((s, x) => (x === "[]" ? `${s}[]` : s ? `${s}.${x}` : x), "");
const covers = (a: Path, b: Path) => a.length <= b.length && a.every((x, i) => x === b[i]);
const touches = (a: Path, b: Path) => covers(a, b) || covers(b, a);

// ---------------------------------------------------------------- expressions

const isExpr = (v: unknown): v is Json => !!v && typeof v === "object" && !Array.isArray(v) && typeof (v as Json).op === "string";

function children(e: Json): Json[] {
  if (e.op === "lit") return [];
  const out: Json[] = [];
  for (const [k, v] of Object.entries(e)) {
    if (Array.isArray(v)) out.push(...v.filter(isExpr));
    else if (isExpr(v)) out.push(v);
    else if ((k === "fields" || k === "cases") && v && typeof v === "object") out.push(...Object.values(v as Json).filter(isExpr));
  }
  return out;
}

/** The source path an expression selects (not computes), or null. */
function selected(e: Json, item: Path | null): Path | null {
  switch (e.op) {
    case "field": return split(e.path);
    case "item": return item;
    case "get": case "index": case "filter": {
      const b = isExpr(e.value) ? selected(e.value, item) : null;
      return b && (e.op === "get" ? [...b, ...split(e.path)] : e.op === "index" ? [...b, "[]"] : b);
    }
    default: return null;
  }
}

/** Reads of `e`; `ops` are the operators outside it, outermost first. */
function collect(e: Json, item: Path | null, ops: string[], out: Read[]): void {
  const push = (path: Path, inner: string[]) => {
    const r = { path, ops: [...ops, ...inner].reverse() };
    if (!out.some((x) => label(x.path) === label(path) && x.ops.join() === r.ops.join())) out.push(r);
  };
  /** Operators of a selection, and the reads of its filter predicates. */
  const chain = (x: Json): string[] => {
    if (x.op === "get") return chain(x.value);
    if (x.op === "index") return ["index", ...chain(x.value)];
    if (x.op !== "filter") return [];
    const over = selected(x.value, item);
    if (isExpr(x.pred)) collect(x.pred, over && [...over, "[]"], [...ops, "filter"], out);
    return ["filter", ...chain(x.value)];
  };
  const path = selected(e, item);
  if (path) return push(path, chain(e));
  if (e.op === "vmap" || e.op === "fold") {
    const over = isExpr(e.value) ? selected(e.value, item) : null;
    const here = [...ops, e.op];
    const inner = over ? chain(e.value) : [];
    if (!over && isExpr(e.value)) collect(e.value, item, here, out);
    if (isExpr(e.init)) collect(e.init, item, here, out);
    if (isExpr(e.body)) collect(e.body, over && [...over, "[]"], [...here, ...inner], out);
    return;
  }
  if (e.op === "match_tag" && isExpr(e.value)) {
    // `item` in every case body is the union value itself, seen as that case's record.
    const over = selected(e.value, item);
    const here = [...ops, "match_tag"];
    const inner = over ? chain(e.value) : [];
    if (over) push(over, ["match_tag", ...inner]);
    else collect(e.value, item, here, out);
    for (const body of [...Object.values<Json>(e.cases ?? {}), e.default]) if (isExpr(body)) collect(body, over, [...here, ...inner], out);
    return;
  }
  for (const c of children(e)) collect(c, item, e.op === "record" ? ops : [...ops, String(e.op)], out);
}

function write(path: Path, e: Json, item: Path | null, ops: string[], out: Write[]): void {
  if (e.op === "record" && e.fields) {
    for (const [k, v] of Object.entries<Json>(e.fields)) if (isExpr(v)) write([...path, k], v, item, ops, out);
    return;
  }
  if (e.op === "vmap" && isExpr(e.body) && e.body.op === "record" && isExpr(e.value)) {
    const over = selected(e.value, item);
    if (over) {
      const before = out.length;
      write([...path, "[]"], e.body, [...over, "[]"], [...ops, "vmap"], out);
      // Which items are written depends on the filter as well.
      if (e.value.op === "filter") {
        const reads: Read[] = [];
        collect(e.value, item, [...ops, "vmap"], reads);
        const pred = reads.filter((r) => label(r.path) !== label(over));
        for (const w of out.slice(before)) w.reads.push(...pred);
      }
      return;
    }
  }
  const reads: Read[] = [];
  collect(e, item, ops, reads);
  out.push({ path, reads });
}

/** Every target path the mapping document writes, with the source paths it reads. */
export function writesOf(spec: Json): Write[] {
  const out: Write[] = [];
  for (const [name, e] of Object.entries<Json>(spec?.mapping ?? {})) if (isExpr(e)) write([name], e, null, [], out);
  return out;
}

// ---------------------------------------------------------------- schema leaves

/** Entity a schema reference (`erp#Order` or {schema, entity}) names in a SchemaIr. */
export function entityOf(ref: unknown, ir: Json | undefined): Json | null {
  const named = typeof ref === "string" ? (ref.includes("#") ? ref.slice(ref.indexOf("#") + 1) : null) : ((ref as Json)?.entity ?? null);
  const entities: Json = ir?.entities ?? {};
  const all = Object.keys(entities);
  return entities[named ?? ir?.root ?? (all.length === 1 ? all[0] : "")] ?? null;
}

/** Leaf fields of a record type: records flattened, items of record lists as `lines[].sku`. */
export function leavesOf(ty: Json | null, entities: Json = {}): { leaves: Leaf[]; truncated: boolean } {
  const leaves: Leaf[] = [];
  let truncated = false;
  const walk = (t0: Json, path: Path, f: Json, depth: number, refs: string[]) => {
    if (leaves.length >= MAX_LEAVES) { truncated = true; return; }
    let t = t0;
    let seen = refs;
    while (t?.kind === "ref" && entities[t.name] && !seen.includes(t.name)) { seen = [...seen, t.name]; t = entities[t.name]; }
    if (depth < MAX_DEPTH && t?.kind === "record" && t.fields?.length) {
      for (const x of t.fields) walk(x.type, [...path, String(x.name)], x, depth + 1, seen);
      return;
    }
    if (depth < MAX_DEPTH && t?.kind === "vector" && t.item) {
      let it = t.item;
      if (it.kind === "ref" && entities[it.name] && !seen.includes(it.name)) it = entities[it.name];
      if (it.kind === "record" && it.fields?.length) return walk(t.item, [...path, "[]"], f, depth + 1, seen);
    }
    const kind = String(t?.kind ?? "opaque");
    leaves.push({ path, label: label(path), type: kind, required: f.required === true, nullable: f.nullable === true, opaque: kind === "opaque" || kind === "ref" });
  };
  if (ty?.kind === "record" || ty?.kind === "ref") walk(ty, [], {}, 0, []);
  return { leaves: leaves.filter((l) => l.path.length > 0), truncated };
}

// ---------------------------------------------------------------- states

/** The verification job whose results describe the version: the newest current one, else the newest. */
export function pickJob(jobs: Json[], ctx: VerdictContext = {}): Json | null {
  const done = jobs.filter((j) => j.kind === "verification" && j.state === "succeeded").reverse();
  return done.find((j) => !staleness(j, ctx) && !(j.verdict === "verified" && !gate(j, ctx).eligible)) ?? done[0] ?? null;
}

function obligationView(r: Json): FieldObligation {
  const v = rowView(r);
  return { id: String(r.id), statusKey: v.statusKey, className: v.className, reason: r.reason ?? null, witness: shownWitnesses(r).length > 0 };
}

/** A counterexample the interpreter replayed, found by the solver or by sampling. */
const violated = (r: Json) => r.status === "COUNTEREXAMPLE" || r.empirical?.status === "TESTED_FAIL";

export interface GraphInput {
  spec: Json;
  source: Json | undefined;
  target: Json | undefined;
  /** Obligation ids of the plan (what a verification of this version checks). */
  plan: string[];
  /** The chosen verification job with its report, if any. */
  job: Json | null;
  ctx?: VerdictContext;
}

export function fieldGraph({ spec, source, target, plan, job, ctx = {} }: GraphInput): FieldGraph {
  const src = leavesOf(entityOf(spec.source, source), source?.entities);
  const tgt = leavesOf(entityOf(spec.target, target), target?.entities);
  const writes = writesOf(spec);
  const results: Json[] = job?.result?.report?.results ?? [];
  const byId = new Map<string, Json>(results.map((r) => [String(r.id), r]));
  const stale = !!job && !!staleness(job, ctx);
  // The gate field explains the verdict; the bound of the profile is checked on its own.
  const limited = !!job && !gate({ result: job.result, input: job.input }, ctx).eligible;
  const ids = [...new Set([...plan, ...byId.keys()])];
  // `collision:<path>` asks that the field stays distinct, `relation:<path>` that its target
  // value keeps the declared relation to it. Both must hold for the field to be preserved.
  const ofField = /^(collision|relation):(.+)$/;
  const fieldObs = ids.flatMap((id) => { const m = ofField.exec(id); return m ? [{ id, kind: m[1], path: split(m[2]) }] : []; });
  const weakened = ((spec.preserve ?? []) as unknown[])
    .filter((p): p is Json => !!p && typeof p === "object" && (!!(p as Json).equiv || !!(p as Json).tolerance))
    .map((p) => split(p.path));
  const allowed = ((spec.lossPolicy?.allow ?? []) as string[]).map(split);
  const retained = ((spec.complement?.fields ?? []) as string[]).map(split);
  const viewOf = (id: string): FieldObligation => {
    const r = byId.get(id);
    if (!r) return { id, statusKey: null, className: "t-UNKNOWN", reason: null, witness: false };
    const v = obligationView(r);
    // A proof of a stale or narrowed run is history, not a current proof.
    return r.status === "PROVED" && (stale || limited) ? { ...v, statusKey: stale ? "graph.provedStale" : "status.PROVED_SCOPED", className: "t-PROVED-scoped" } : v;
  };

  const edges: Edge[] = [];
  const sources: SourceRow[] = src.leaves.map((leaf, from) => {
    const targets: SourceRow["targets"] = [];
    const to = new Set<number>();
    for (const w of writes) {
      for (const r of w.reads) {
        if (!touches(r.path, leaf.path)) continue;
        const copied = r.ops.every((o) => o === "vmap" || o === "filter" || o === "index");
        const rest = label(leaf.path.slice(r.path.length).filter((x) => x !== "[]"));
        const under = tgt.leaves.map((x, i) => ({ x, i })).filter(({ x }) => touches(w.path, x.path));
        // A copied record keeps its field names: `customer.name` goes to `buyer.name` only.
        const same = copied && rest ? under.filter(({ x }) => label(x.path.slice(w.path.length).filter((s) => s !== "[]")) === rest) : under;
        same.forEach(({ i }) => to.add(i));
        const names = same.length ? same.map(({ x }) => x.label) : [label(w.path)];
        for (const n of names) if (!targets.some((t) => t.label === n && t.ops.join() === r.ops.join())) targets.push({ label: n, ops: r.ops });
      }
    }
    const mine = fieldObs.filter((c) => touches(c.path, leaf.path));
    const full = mine.filter((c) => c.kind === "collision" && covers(c.path, leaf.path));
    const rows = mine.map((c) => byId.get(c.id));
    let state: FieldState;
    let whyKey: string | null = null;
    if (mine.length > 0) {
      const proved = full.length > 0 && rows.every((r) => r?.status === "PROVED" && !(r.narrowed?.length > 0));
      if (!job || rows.some((r) => r === undefined)) [state, whyKey] = ["unproved", "graph.whyNotVerified"];
      else if (stale) [state, whyKey] = ["unproved", "graph.whyStale"];
      else if (rows.some((r) => violated(r!))) state = "lossy";
      else if (proved && !limited) state = weakened.some((p) => touches(p, leaf.path)) ? "equivalent" : "preserved";
      else [state, whyKey] = ["unproved", limited || rows.some((r) => r!.narrowed?.length > 0) ? "graph.whyNarrowed" : "graph.whyUnknown"];
    } else if (retained.some((p) => covers(p, leaf.path))) state = "retained";
    else if (allowed.some((p) => covers(p, leaf.path))) state = "allowed";
    else state = targets.length > 0 ? "used" : "unmapped";
    for (const i of to) edges.push({ from, to: i, state });
    return { ...leaf, state, whyKey, targets, obligations: mine.map((c) => viewOf(c.id)) };
  });

  const targets: TargetRow[] = tgt.leaves.map((leaf, i) => ({
    ...leaf,
    written: writes.some((w) => touches(w.path, leaf.path)),
    sources: edges.filter((e) => e.to === i).map((e) => sources[e.from].label),
  }));
  return { sources, targets, edges, whole: ids.filter((id) => !ofField.test(id)).map(viewOf), truncated: src.truncated || tgt.truncated };
}

/** Number of source fields per state, in the order of FIELD_STATES. */
export function stateCounts(rows: SourceRow[]): Array<{ state: FieldState; n: number }> {
  return FIELD_STATES.map((state) => ({ state, n: rows.filter((r) => r.state === state).length })).filter((x) => x.n > 0);
}
