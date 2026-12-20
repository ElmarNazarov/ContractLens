// The contract of a mapping as the server parsed it (`spec` of a mapping revision): what it
// preserves, under which equivalences and tolerances, which losses it allows or prohibits
// and what it keeps in a complement (CL-FR-10, CL-FR-18). `contractDiff` compares two specs
// and follows crates/core/src/weakening.rs, so the editor can say what weakens the contract
// before anything is saved; the server repeats the comparison when a revision is approved.
import { ExactNumber, numberText, stringify } from "./json";

type Json = Record<string, any>;

/** `to` and `relation` (the declared relation to a target field) are not edited here, but they are
 *  kept: saving the contract must never drop them. */
export interface Preserved { path: string; equiv: string[][]; tolerance: string; rationale: string; to?: string; relation?: unknown }
export interface Complement { fields: string[]; key: string; allowSensitive: boolean; ttlSeconds: string }
export interface Contract {
  preserve: Preserved[];
  allow: string[];
  prohibited: string[];
  severity: Record<string, string>;
  complementStorage: boolean;
  reviewer: string;
  rationale: string;
  complement: Complement | null;
}

export const SEVERITIES = ["low", "medium", "high", "critical"] as const;

export function contractOf(spec: Json): Contract {
  const l: Json = spec?.lossPolicy ?? {};
  const c: Json | null = spec?.complement ?? null;
  return {
    preserve: (spec?.preserve ?? []).map((p: any) =>
      typeof p === "string" ? { path: p, equiv: [], tolerance: "", rationale: "" } : { path: String(p.path), equiv: p.equiv ?? [], tolerance: p.tolerance ?? "", rationale: p.rationale ?? "", ...(p.to ? { to: String(p.to), ...(unset(p.relation) ? {} : { relation: p.relation }) } : {}) }),
    allow: l.allow ?? [],
    prohibited: l.prohibited ?? [],
    severity: l.severity ?? {},
    complementStorage: l.complement === "enabled",
    reviewer: l.reviewer ?? "",
    rationale: l.rationale ?? "",
    complement: c && { fields: c.fields ?? [], key: c.key ?? "", allowSensitive: c.allowSensitive === true, ttlSeconds: numberText(c.ttlSeconds) ?? "" },
  };
}

/** The three contract sections of a mapping document, without fields at their default. */
export function sectionsOf(c: Contract): { preserve: unknown; lossPolicy: Json; complement: Json | null } {
  const loss: Json = {};
  if (c.allow.length) loss.allow = c.allow;
  if (c.prohibited.length) loss.prohibited = c.prohibited;
  loss.complement = c.complementStorage ? "enabled" : "disabled";
  const severity = Object.fromEntries(Object.entries(c.severity).filter(([p, s]) => s && (c.allow.includes(p) || c.prohibited.includes(p))));
  if (Object.keys(severity).length) loss.severity = severity;
  if (c.reviewer) loss.reviewer = c.reviewer;
  if (c.rationale) loss.rationale = c.rationale;
  const k = c.complement;
  return {
    preserve: c.preserve.map((p) => {
      const equiv = p.equiv.filter((x) => x.length > 0);
      if (!equiv.length && !p.tolerance && !p.rationale && !p.to) return p.path;
      return { path: p.path, ...(equiv.length ? { equiv } : {}), ...(p.tolerance ? { tolerance: p.tolerance } : {}), ...(p.rationale ? { rationale: p.rationale } : {}), ...(p.to ? { to: p.to, ...(unset(p.relation) ? {} : { relation: p.relation }) } : {}) };
    }),
    lossPolicy: loss,
    complement: k && {
      fields: k.fields,
      ...(k.key ? { key: k.key } : {}),
      ...(k.allowSensitive ? { allowSensitive: true } : {}),
      ...(k.ttlSeconds ? { ttlSeconds: new ExactNumber(k.ttlSeconds) } : {}),
    },
  };
}

const same = (a: unknown, b: unknown) => stringify(a ?? null) === stringify(b ?? null);

/** The sections in which `next` differs from `prev` (null removes the section). */
export function changedSections(prev: Contract, next: Contract): Record<string, unknown> {
  const a: Json = sectionsOf(prev);
  const b: Json = sectionsOf(next);
  return Object.fromEntries(Object.keys(b).filter((k) => !same(a[k], b[k])).map((k) => [k, b[k]]));
}

/** `spec` with the contract replaced, for comparison with an approved one. */
export function specWith(spec: Json, c: Contract): Json {
  const s = sectionsOf(c);
  const { complement: _, ...rest } = spec;
  return { ...rest, preserve: s.preserve, lossPolicy: s.lossPolicy, ...(s.complement ? { complement: s.complement } : {}) };
}

/** Whether the server read the saved text as the contract that was edited, with everything
 *  outside the contract unchanged from `base`. */
export function savedAsIntended(base: Json, intended: Contract, saved: Json): boolean {
  const rest = (s: Json) => Object.fromEntries(Object.entries(s).filter(([k]) => !["preserve", "lossPolicy", "complement"].includes(k)).sort(([a], [b]) => (a < b ? -1 : 1)));
  return same(sectionsOf(intended), sectionsOf(contractOf(saved))) && same(rest(base), rest(saved));
}

/** Problems that make the edited contract unusable, as i18n keys. */
export function contractProblems(c: Contract): Array<{ key: string; vars?: Record<string, string> }> {
  const out: Array<{ key: string; vars?: Record<string, string> }> = [];
  const badPath = (p: string) => !p || p.split(".").some((x) => !x);
  const all = [...c.preserve.map((p) => p.path), ...c.allow, ...c.prohibited, ...(c.complement?.fields ?? []), ...(c.complement?.key ? [c.complement.key] : [])];
  for (const p of new Set(all.filter(badPath))) out.push({ key: "policy.badPath", vars: { path: p } });
  for (const p of c.preserve) {
    if (p.tolerance && !decimal(p.tolerance)) out.push({ key: "policy.badTolerance", vars: { path: p.path } });
    const seen = p.equiv.flat();
    if (new Set(seen).size !== seen.length) out.push({ key: "policy.valueTwice", vars: { path: p.path } });
  }
  if (c.complement) {
    if (c.complement.ttlSeconds && !/^[1-9]\d{0,18}$/.test(c.complement.ttlSeconds)) out.push({ key: "policy.badTtl" });
    if (!c.complement.key) out.push({ key: "policy.needKey" });
    if (!c.complementStorage) out.push({ key: "policy.storageOff" });
  } else if (c.complementStorage) out.push({ key: "policy.noComplementFields" });
  return out;
}

// ------------------------------------------------------------------ comparison

/** `WeakeningKind` of crates/core/src/weakening.rs. */
export const WEAKENING_KINDS = [
  "mode_changed", "preserve_removed", "equivalence_widened", "tolerance_widened", "relation_removed", "relation_changed",
  "invariant_removed", "invariant_changed", "domain_narrowed", "target_domain_narrowed",
  "loss_allowed", "prohibition_removed", "complement_enabled", "complement_field_added", "complement_sensitive_allowed", "complement_retention_extended",
  "join_loss_declared",
] as const;
export type WeakeningKind = (typeof WEAKENING_KINDS)[number];

/** Changes the server does not count either way. `rule` is a domain rule that changed in a
 *  part the server does not compare, which a person has to judge. */
export const OTHER_KINDS = ["source", "target", "mapping", "inverse", "rationale", "reviewer", "severity", "complement_key", "rule", "description"] as const;
export type OtherKind = (typeof OTHER_KINDS)[number];

export interface Change {
  effect: "weakens" | "strengthens" | "check" | "other";
  kind: WeakeningKind | OtherKind;
  /** JSON pointer into the mapping document. */
  at: string;
  before: string | null;
  after: string | null;
}

const esc = (p: string) => p.replaceAll("~", "~0").replaceAll("/", "~1");

/** Digits and scale of an exact decimal text, or null when it is not one. */
function decimal(s: unknown): { units: bigint; scale: number } | null {
  const m = /^\s*([+-]?)(\d*)(?:\.(\d*))?(?:[eE]([+-]?\d{1,3}))?\s*$/.exec(String(s ?? ""));
  if (!m || (!m[2] && !m[3])) return null;
  const frac = m[3] ?? "";
  let scale = frac.length - Number(m[4] ?? 0);
  let units = BigInt(`${m[2]}${frac}`);
  if (scale < 0) { units *= 10n ** BigInt(-scale); scale = 0; }
  return { units: m[1] === "-" ? -units : units, scale };
}

/** Exact comparison of two decimal texts; null when either is not a decimal. */
export function compareDecimal(a: unknown, b: unknown): -1 | 0 | 1 | null {
  const x = decimal(a);
  const y = decimal(b);
  if (!x || !y) return null;
  const s = Math.max(x.scale, y.scale);
  const d = x.units * 10n ** BigInt(s - x.scale) - y.units * 10n ** BigInt(s - y.scale);
  return d < 0n ? -1 : d > 0n ? 1 : 0;
}

/** Keys of a domain rule the server compares. */
const RULE_KEYS = ["min", "max", "maxFractionDigits", "values", "minItems", "maxItems", "maxLen", "notNull", "required", "closed", "decimalScale", "minMinor", "maxMinor"];
const unset = (v: unknown) => v === undefined || v === null || v === false;

function narrowedKeys(old: Json, next: Json): string[] {
  const bound = (k: string, worse: number) => {
    if (unset(next[k])) return false;
    if (unset(old[k])) return true;
    const c = compareDecimal(next[k], old[k]);
    return c === null || c === worse;
  };
  // Bounds in minor units are compared as exact amounts; without a scale they cannot be compared,
  // which counts as narrowed.
  const minor = (r: Json, k: string) => (unset(r.decimalScale) ? "" : `${numberText(r[k]) ?? ""}e-${numberText(r.decimalScale) ?? ""}`);
  const minorBound = (k: string, worse: number) => {
    if (unset(next[k])) return false;
    if (unset(old[k])) return true;
    const c = compareDecimal(minor(next, k), minor(old, k));
    return c === null || c === worse;
  };
  return RULE_KEYS.filter((k) => {
    if (k === "minMinor") return minorBound(k, 1);
    if (k === "maxMinor") return minorBound(k, -1);
    if (k === "min" || k === "minItems") return bound(k, 1);
    if (k === "values") return Array.isArray(next.values) && (!Array.isArray(old.values) || old.values.some((v: string) => !next.values.includes(v)));
    if (k === "notNull" || k === "required" || k === "closed") return next[k] === true && old[k] !== true;
    return bound(k, -1);
  });
}

function pairs(classes: string[][]): string[] {
  const out = new Set<string>();
  for (const c of classes) c.forEach((a, i) => c.slice(i + 1).forEach((b) => { if (a !== b) out.add(a < b ? `${a} = ${b}` : `${b} = ${a}`); }));
  return [...out].sort();
}

const text = (v: unknown): string | null => (unset(v) ? null : typeof v === "string" ? v : stringify(v));
const pick = (o: Json, keys: string[]) => {
  const e = keys.filter((k) => !unset(o?.[k])).map((k) => `${k}: ${text(o[k])}`);
  return e.length ? e.join(", ") : null;
};

interface Join { loss: string; max: bigint; keep: boolean }
const joinText = (j: Join) => `${j.loss} (max_matches: ${j.max}${j.keep ? ", keep_unmatched" : ""})`;

/** Every `join` of the mapping and its inverse, by JSON pointer. */
function joins(spec: Json): Map<string, Join> {
  const out = new Map<string, Join>();
  const walk = (e: any, at: string) => {
    if (Array.isArray(e)) { e.forEach((x, i) => walk(x, `${at}/${i}`)); return; }
    if (e === null || typeof e !== "object" || e instanceof ExactNumber || e.op === "lit") return;
    if (e.op === "join") out.set(at, { loss: String(e.loss ?? ""), max: BigInt(numberText(e.max_matches) ?? "0"), keep: e.keep_unmatched === true });
    for (const [k, v] of Object.entries(e)) walk(v, `${at}/${esc(k)}`);
  };
  for (const part of ["mapping", "inverse"]) for (const [k, e] of Object.entries(spec[part] ?? {})) walk(e, `/${part}/${esc(k)}`);
  return out;
}

/** Everything `next` weakens compared with `prev` (null: never approved, every assumption
 *  counts). Same rules as `diff` in crates/core/src/weakening.rs. */
export function weakenings(prev: Json | null, next: Json): Change[] {
  const out: Change[] = [];
  const push = (kind: WeakeningKind, at: string, before: string | null, after: string | null) => out.push({ effect: "weakens", kind, at, before, after });
  const n = contractOf(next);
  const p = prev ? contractOf(prev) : null;
  if (prev && prev.mode !== next.mode) push("mode_changed", "/mode", text(prev.mode), text(next.mode));

  const old = new Map((p?.preserve ?? []).map((x) => [x.path, x]));
  const now = new Map(n.preserve.map((x) => [x.path, x]));
  if (p && (next.mode === "preserve_selected" || next.mode === "lens")) {
    for (const path of new Set([...old.keys(), ...p.prohibited])) {
      if (!now.has(path) && !n.prohibited.includes(path)) push("preserve_removed", `/preserve/${esc(path)}`, path, null);
    }
  }
  for (const [path, x] of now) {
    const was = old.get(path);
    const before = pairs(was?.equiv ?? []);
    const added = pairs(x.equiv).filter((e) => !before.includes(e));
    if (added.length) push("equivalence_widened", `/preserve/${esc(path)}`, before.join("; ") || null, added.join("; "));
    if (x.tolerance) {
      const c = was?.tolerance ? compareDecimal(x.tolerance, was.tolerance) : 1;
      if (c === null || c === 1) push("tolerance_widened", `/preserve/${esc(path)}`, was?.tolerance || null, x.tolerance);
    }
  }
  // Declared relations and invariants: adding one strengthens; whether a changed one is weaker
  // is not decidable, so every change is listed.
  const relation = (x: Preserved) => `${x.to}: ${text(x.relation ?? "exact")}`;
  for (const [path, was] of old) {
    if (!was.to) continue;
    const x = now.get(path);
    if (!x?.to) push("relation_removed", `/preserve/${esc(path)}`, relation(was), null);
    else if (relation(x) !== relation(was)) push("relation_changed", `/preserve/${esc(path)}`, relation(was), relation(x));
  }
  const invariants: Json[] = next.invariants ?? [];
  for (const was of (prev?.invariants ?? []) as Json[]) {
    if (invariants.some((i) => stringify(i.expr) === stringify(was.expr))) continue;
    const name = String(was.name).trim();
    const x = invariants.find((i) => String(i.name).trim() === name);
    push(x ? "invariant_changed" : "invariant_removed", `/invariants/${esc(name)}`, text(was.expr), x ? text(x.expr) : null);
  }
  for (const [key, kind] of [["domain", "domain_narrowed"], ["targetDomain", "target_domain_narrowed"]] as const) {
    for (const [path, rule] of Object.entries<Json>(next[key] ?? {})) {
      const was: Json = prev?.[key]?.[path] ?? {};
      const keys = narrowedKeys(was, rule);
      if (keys.length) push(kind, `/${key}/${esc(path)}`, pick(was, keys), pick(rule, keys));
    }
  }
  for (const a of n.allow) if (!p?.allow.includes(a)) push("loss_allowed", `/lossPolicy/allow/${esc(a)}`, null, a);
  for (const a of p?.prohibited ?? []) if (!n.prohibited.includes(a)) push("prohibition_removed", `/lossPolicy/prohibited/${esc(a)}`, a, null);
  if (n.complementStorage && !p?.complementStorage) push("complement_enabled", "/lossPolicy/complement", p ? "disabled" : null, "enabled");
  if (n.complement) {
    const o = p?.complement ?? null;
    for (const f of n.complement.fields) if (!o?.fields.includes(f)) push("complement_field_added", `/complement/fields/${esc(f)}`, null, f);
    if (n.complement.allowSensitive && !o?.allowSensitive) push("complement_sensitive_allowed", "/complement/allowSensitive", o ? "false" : null, "true");
    if (o?.ttlSeconds && (!n.complement.ttlSeconds || compareDecimal(n.complement.ttlSeconds, o.ttlSeconds) === 1)) {
      push("complement_retention_extended", "/complement/ttlSeconds", o.ttlSeconds, n.complement.ttlSeconds || null);
    }
  }
  // Joins: no proof covers one, so its declared loss is all a reviewer has.
  const before = prev ? joins(prev) : new Map<string, Join>();
  for (const [at, j] of joins(next)) {
    const was = before.get(at);
    if (!was || was.loss !== j.loss || (was.keep && !j.keep) || was.max > j.max) push("join_loss_declared", at, was ? joinText(was) : null, joinText(j));
  }
  const seen = new Set<string>();
  return out
    .filter((c) => { const k = `${c.kind} ${c.at}`; return !seen.has(k) && !!seen.add(k); })
    .sort((a, b) => (a.at < b.at ? -1 : a.at > b.at ? 1 : 0));
}

/** The semantic difference between an approved spec and another one: weakenings first, then
 *  what a person has to judge, what is stricter, and changes that are re-proved anyway. */
export function contractDiff(prev: Json | null, next: Json): Change[] {
  const weak = weakenings(prev, next);
  if (!prev) return weak;
  const id = (c: Change) => `${c.kind} ${c.at}`;
  const weakIds = new Set(weak.map(id));
  const strong: Change[] = weakenings(next, prev)
    .filter((c) => c.kind !== "mode_changed" && !(weakIds.has(id(c)) && c.before === weak.find((w) => id(w) === id(c))?.after))
    .map((c) => ({ ...c, effect: "strengthens", before: c.after, after: c.before }));
  const other: Change[] = [];
  const add = (kind: OtherKind, at: string, a: unknown, b: unknown, effect: Change["effect"] = "other") => {
    if (!same(a, b)) other.push({ effect, kind, at, before: text(a), after: text(b) });
  };
  const keys = (a: Json | undefined, b: Json | undefined) => [...new Set([...Object.keys(a ?? {}), ...Object.keys(b ?? {})])].sort();
  add("source", "/source", prev.source, next.source, "check");
  add("target", "/target", prev.target, next.target, "check");
  add("description", "/description", prev.description, next.description);
  for (const k of keys(prev.mapping, next.mapping)) add("mapping", `/mapping/${esc(k)}`, prev.mapping?.[k], next.mapping?.[k]);
  for (const k of keys(prev.inverse, next.inverse)) add("inverse", `/inverse/${esc(k)}`, prev.inverse?.[k], next.inverse?.[k]);
  for (const d of ["domain", "targetDomain"]) {
    for (const path of keys(prev[d], next[d])) {
      const rest = (r: Json | undefined) => pick(r ?? {}, keys(prev[d]?.[path], next[d]?.[path]).filter((k) => !RULE_KEYS.includes(k)));
      add("rule", `/${d}/${esc(path)}`, rest(prev[d]?.[path]), rest(next[d]?.[path]), "check");
    }
  }
  const a = contractOf(prev);
  const b = contractOf(next);
  for (const x of b.preserve) {
    const was = a.preserve.find((o) => o.path === x.path);
    if (was) add("rationale", `/preserve/${esc(x.path)}`, was.rationale || null, x.rationale || null);
  }
  add("rationale", "/lossPolicy/rationale", a.rationale || null, b.rationale || null);
  add("reviewer", "/lossPolicy/reviewer", a.reviewer || null, b.reviewer || null);
  for (const k of keys(a.severity, b.severity)) add("severity", `/lossPolicy/severity/${esc(k)}`, a.severity[k], b.severity[k]);
  add("complement_key", "/complement/key", a.complement?.key || null, b.complement?.key || null, "check");
  // A finite lifetime appearing on a complement that had none is stricter; a first complement
  // is listed through its fields.
  const order = { weakens: 0, check: 1, strengthens: 2, other: 3 };
  return [...weak, ...strong, ...other].sort((x, y) => order[x.effect] - order[y.effect]);
}

/** The approved, non-revoked version a new revision is compared with: the newest by approval
 *  time (`latest_approved_version` of the server). */
export function approvedBase(versions: Json[]): Json | null {
  return versions.filter((v) => !v.revokedAt).reduce<Json | null>((best, v) => {
    if (!best) return v;
    const d = Number(v.approvedAt ?? 0) - Number(best.approvedAt ?? 0);
    return d > 0 || (d === 0 && String(v.id) > String(best.id)) ? v : best;
  }, null);
}

/** Dotted paths of the fields of a record entity; list items are not entered. */
export function fieldPaths(ir: Json | null | undefined, entity: string): Array<{ path: string; annotations: Json; leaf: boolean }> {
  const out: Array<{ path: string; annotations: Json; leaf: boolean }> = [];
  const walk = (ty: Json | undefined, prefix: string) => {
    if (ty?.kind !== "record") return;
    for (const f of ty.fields ?? []) {
      const path = prefix ? `${prefix}.${f.name}` : String(f.name);
      out.push({ path, annotations: f.annotations ?? {}, leaf: f.type?.kind !== "record" });
      walk(f.type, path);
    }
  };
  walk(ir?.entities?.[entity], "");
  return out;
}
