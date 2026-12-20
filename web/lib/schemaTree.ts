// Format viewer model (spec §3 Project Builder: "format viewer with annotated constraints
// and unsupported paths"). Builds a tree from the canonical SchemaIr (crates/core/src/schema.rs)
// with one chip per constraint, opaque types marked, and every retained unsupported source
// constraint attached to the field whose source pointer contains it. Bounds are shown as
// exact texts: int bounds through `lib/json` (i64 beyond 2^53), decimal bounds verbatim.
import { numberText, stringify } from "./json";

export interface Chip {
  /** i18n key, e.g. `chip.min`. */
  key: string;
  vars?: Record<string, string>;
  tone?: "warn" | "pii" | "info";
}

export interface Unsupported { path: string; keyword: string; reason: string; value?: unknown }

export interface TreeNode {
  id: string;
  label: string;
  /** i18n key of the type, e.g. `ty.decimal`. */
  typeKey: string;
  typeVars?: Record<string, string>;
  chips: Chip[];
  /** Reason of an opaque (unsupported) type. */
  opaque?: string;
  unsupported: Unsupported[];
  source?: { pointer?: string; line?: number };
  children: TreeNode[];
}

type Json = Record<string, any>;

const n = (v: unknown) => numberText(v) ?? String(v);

function typeChips(ty: Json): { typeKey: string; typeVars?: Record<string, string>; chips: Chip[]; opaque?: string } {
  const chips: Chip[] = [];
  const kind = String(ty?.kind ?? "opaque");
  switch (kind) {
    case "int":
      if (ty.min !== undefined) chips.push({ key: "chip.min", vars: { v: n(ty.min) } });
      if (ty.max !== undefined) chips.push({ key: "chip.max", vars: { v: n(ty.max) } });
      return { typeKey: "ty.int", chips };
    case "decimal":
      // Decimal bounds are strings in the IR: shown verbatim, never converted to a number.
      if (ty.min !== undefined) chips.push({ key: "chip.min", vars: { v: String(ty.min) } });
      if (ty.max !== undefined) chips.push({ key: "chip.max", vars: { v: String(ty.max) } });
      if (ty.maxFractionDigits !== undefined) chips.push({ key: "chip.maxFractionDigits", vars: { v: n(ty.maxFractionDigits) }, tone: "warn" });
      return { typeKey: "ty.decimal", typeVars: { p: n(ty.precision), s: n(ty.scale) }, chips };
    case "enum":
      chips.push({ key: "chip.enum", vars: { v: (ty.values ?? []).join(", ") } });
      return { typeKey: "ty.enum", chips };
    case "string":
    case "identifier":
      if (kind === "identifier" && ty.namespace) chips.push({ key: "chip.namespace", vars: { v: String(ty.namespace) } });
      if (ty.minLen) chips.push({ key: "chip.minLen", vars: { v: n(ty.minLen) } });
      if (ty.maxLen !== undefined) chips.push({ key: "chip.maxLen", vars: { v: n(ty.maxLen) } });
      if (ty.pattern !== undefined) chips.push({ key: "chip.pattern", vars: { v: String(ty.pattern) } });
      if (ty.format !== undefined) chips.push({ key: "chip.format", vars: { v: String(ty.format) } });
      if (ty.charset !== undefined) chips.push({ key: "chip.charset", vars: { v: String(ty.charset) } });
      return { typeKey: `ty.${kind}`, chips };
    case "vector":
      if (ty.minLen) chips.push({ key: "chip.minLen", vars: { v: n(ty.minLen) } });
      if (ty.maxLen !== undefined) chips.push({ key: "chip.maxLen", vars: { v: n(ty.maxLen) } });
      if (ty.unique) chips.push({ key: "chip.unique" });
      return { typeKey: "ty.vector", chips };
    case "record":
      if (ty.closed) chips.push({ key: "chip.closed" });
      return { typeKey: "ty.record", chips };
    case "ref":
      return { typeKey: "ty.ref", typeVars: { v: String(ty.name ?? "") }, chips };
    case "nullable": {
      const of = typeChips(ty.of ?? {});
      return { ...of, chips: [...of.chips, { key: "chip.nullable" }] };
    }
    case "tagged_union":
      return { typeKey: "ty.tagged_union", typeVars: { v: String(ty.discriminator ?? "") }, chips };
    case "opaque":
      return { typeKey: "ty.opaque", chips, opaque: String(ty.reason ?? "") };
    case "bool":
    case "timestamp":
    case "date":
    case "null":
      return { typeKey: `ty.${kind}`, chips };
    default:
      return { typeKey: "ty.other", typeVars: { v: kind }, chips };
  }
}

function fieldChips(f: Json): Chip[] {
  const chips: Chip[] = [{ key: f.required ? "chip.required" : "chip.optional" }];
  if (f.nullable) chips.push({ key: "chip.nullable" });
  if (f.default !== undefined) chips.push({ key: "chip.default", vars: { v: stringify(f.default) } });
  const a: Json = f.annotations ?? {};
  if (a.pii) chips.push({ key: "chip.pii", tone: "pii" });
  if (a.identity) chips.push({ key: "chip.identity" });
  if (a.unit) chips.push({ key: "chip.unit", vars: { v: String(a.unit) } });
  if (a.dimension) chips.push({ key: "chip.dimension", vars: { v: String(a.dimension) } });
  if (a.currencyField) chips.push({ key: "chip.currencyField", vars: { v: String(a.currencyField) } });
  if (a.equality) chips.push({ key: "chip.equality", vars: { v: String(a.equality) } });
  if (a.meaning) chips.push({ key: "chip.meaning", vars: { v: String(a.meaning) }, tone: "info" });
  return chips;
}

function node(id: string, label: string, ty: Json, extra: Partial<TreeNode> = {}, chipsFirst: Chip[] = []): TreeNode {
  const t = typeChips(ty);
  const children: TreeNode[] = [];
  // `Nullable<T>` is shown as T with a chip, so its own structure stays visible.
  while (ty?.kind === "nullable" && ty.of) ty = ty.of;
  if (ty?.kind === "tagged_union") {
    for (const c of ty.cases ?? []) children.push(node(`${id}/${ty.discriminator}=${c.tag}`, `${ty.discriminator} = ${c.tag}`, c.type ?? {}));
  } else if (ty?.kind === "record") {
    for (const f of ty.fields ?? []) {
      children.push(node(`${id}/${f.name}`, String(f.name), f.type, { source: f.source }, fieldChips(f)));
    }
  } else if (ty?.kind === "vector" && ty.item) {
    children.push(node(`${id}/[]`, "[ ]", ty.item));
  }
  return { id, label, typeKey: t.typeKey, typeVars: t.typeVars, chips: [...chipsFirst, ...t.chips], opaque: t.opaque, unsupported: [], children, ...extra };
}

const contains = (outer: string, inner: string) => inner === outer || inner.startsWith(`${outer}/`) || inner.startsWith(`${outer}.`);

/** The tree of a SchemaIr, with unsupported constraints attached to their fields. */
export function schemaTree(ir: Json): { roots: TreeNode[]; unattached: Unsupported[] } {
  const roots = Object.entries<Json>(ir?.entities ?? {}).map(([name, ty]) => node(name, name, ty));
  const unattached: Unsupported[] = [];
  const all: TreeNode[] = [];
  const walk = (x: TreeNode) => { all.push(x); x.children.forEach(walk); };
  roots.forEach(walk);
  for (const u of (ir?.unsupported ?? []) as Unsupported[]) {
    const path = String(u.path ?? "");
    let best: TreeNode | null = null;
    for (const x of all) {
      const p = x.source?.pointer;
      if (p && contains(p, path) && (!best || p.length > (best.source?.pointer?.length ?? 0))) best = x;
    }
    if (!best) {
      best = roots.find((r) => path === r.label || path.endsWith(`/${r.label}`) || path.includes(`/${r.label}/`) || contains(r.label, path)) ?? null;
    }
    if (best) best.unsupported.push(u);
    else unattached.push(u);
  }
  return { roots, unattached };
}

/** Ids of the nodes visible when `expanded` holds the ids of open nodes. */
export function visible(roots: TreeNode[], expanded: Set<string>): Array<{ node: TreeNode; level: number; parent: string | null }> {
  const out: Array<{ node: TreeNode; level: number; parent: string | null }> = [];
  const walk = (x: TreeNode, level: number, parent: string | null) => {
    out.push({ node: x, level, parent });
    if (expanded.has(x.id)) x.children.forEach((c) => walk(c, level + 1, x.id));
  };
  roots.forEach((r) => walk(r, 1, null));
  return out;
}

/** Ids of every node with an opaque type or an unsupported constraint, and their ancestors. */
export function flaggedPaths(roots: TreeNode[]): Set<string> {
  const out = new Set<string>();
  const walk = (x: TreeNode, chain: string[]): boolean => {
    let hit = !!x.opaque || x.unsupported.length > 0;
    for (const c of x.children) hit = walk(c, [...chain, x.id]) || hit;
    if (hit) [...chain, x.id].forEach((id) => out.add(id));
    return hit;
  };
  roots.forEach((r) => walk(r, []));
  return out;
}
