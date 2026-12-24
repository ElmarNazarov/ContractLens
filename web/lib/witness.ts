// Structured view of a replayed witness (Counterexample Lab, spec §3 and §8.3). A witness
// input marks an absent field as {"$missing": true}; Missing, null and values are kept apart
// (CONTRIBUTING.md: missing is not null). Numbers are the exact texts from `lib/json`.
import { numberText, stringify } from "./json";

export type Cell =
  | { kind: "missing" }
  | { kind: "null" }
  | { kind: "absent" }
  | { kind: "value"; type: "string" | "number" | "bool" | "list" | "record"; text: string };

export interface Row {
  path: string;
  cells: Cell[];
  /** True when the inputs disagree at this path (two or more inputs). */
  differs: boolean;
}

export const isMissing = (v: unknown): boolean =>
  !!v && typeof v === "object" && !Array.isArray(v) && Object.keys(v as object).length === 1 && (v as Record<string, unknown>).$missing === true;

export function cell(v: unknown): Cell {
  if (v === undefined) return { kind: "absent" };
  if (v === null) return { kind: "null" };
  if (isMissing(v)) return { kind: "missing" };
  const n = numberText(v);
  if (n !== null) return { kind: "value", type: "number", text: n };
  if (typeof v === "string") return { kind: "value", type: "string", text: JSON.stringify(v) };
  if (typeof v === "boolean") return { kind: "value", type: "bool", text: String(v) };
  if (Array.isArray(v)) return { kind: "value", type: "list", text: stringify(v) };
  return { kind: "value", type: "record", text: stringify(v) };
}

/** (path, leaf) pairs of a value: records by `a.b`, list items by `a[0]`. */
export function flatten(v: unknown, prefix = ""): Array<[string, unknown]> {
  if (v === null || v === undefined || isMissing(v) || typeof v !== "object" || numberText(v) !== null) return [[prefix, v]];
  if (Array.isArray(v)) {
    if (v.length === 0) return [[prefix, v]];
    return v.flatMap((x, i) => flatten(x, `${prefix}[${i}]`));
  }
  const keys = Object.keys(v as object);
  if (keys.length === 0) return [[prefix, v]];
  return keys.flatMap((k) => flatten((v as Record<string, unknown>)[k], prefix ? `${prefix}.${k}` : k));
}

const same = (a: Cell, b: Cell) => a.kind === b.kind && (a.kind !== "value" || (b.kind === "value" && a.type === b.type && a.text === b.text));

/** One row per leaf path over all inputs, in order of first appearance. */
export function witnessRows(inputs: unknown[]): Row[] {
  const flat = inputs.map((x) => new Map(flatten(x)));
  const paths: string[] = [];
  const seen = new Set<string>();
  for (const m of flat) for (const p of m.keys()) if (!seen.has(p)) { seen.add(p); paths.push(p); }
  return paths.map((path) => {
    const cells = flat.map((m) => (m.has(path) ? cell(m.get(path)) : cell(undefined)));
    return { path, cells, differs: cells.length > 1 && cells.some((c) => !same(c, cells[0])) };
  });
}

/** A runtime error the reference interpreter reported instead of a value. */
export function runtimeError(v: unknown): { code: string; at: string; message: string } | null {
  if (!v || typeof v !== "object" || Array.isArray(v)) return null;
  const keys = Object.keys(v);
  const e = (v as Record<string, any>).error;
  if (keys.length === 1 && e && typeof e === "object" && typeof e.code === "string" && typeof e.message === "string") {
    return { code: e.code, at: typeof e.at === "string" ? e.at : "", message: e.message };
  }
  return null;
}

/** Obligation kinds whose observed outcome may be an interpreter error (see crates/verify). */
const MAY_FAIL = new Set(["totality", "invariant", "relation", "roundtrip_left", "roundtrip_right", "inverse_totality", "lens_get_put", "lens_put_get"]);

/** i18n keys naming the inputs and the observed outcome of a witness of `kind`. */
export function roles(kind: string, inputs: number): { inputs: string[]; observed: string; mayFail: boolean } {
  const mayFail = MAY_FAIL.has(kind);
  switch (kind) {
    case "collision":
      return { inputs: ["lab.input1", "lab.input2"], observed: "lab.observed.collision", mayFail };
    case "invariant":
    case "relation":
      return { inputs: ["lab.source"], observed: "lab.observed.invariant", mayFail };
    case "target_validity":
      return { inputs: ["lab.source"], observed: "lab.observed.target_validity", mayFail };
    case "totality":
      return { inputs: ["lab.source"], observed: "lab.observed.totality", mayFail };
    case "roundtrip_left":
      return { inputs: ["lab.source"], observed: "lab.observed.roundtrip_left", mayFail };
    case "roundtrip_right":
      return { inputs: ["lab.targetValue"], observed: "lab.observed.roundtrip_right", mayFail };
    case "inverse_totality":
      return inputs > 1
        ? { inputs: ["lab.source", "lab.view"], observed: "lab.observed.put", mayFail }
        : { inputs: ["lab.targetValue"], observed: "lab.observed.inverse_totality", mayFail };
    case "lens_get_put":
      return { inputs: ["lab.source"], observed: "lab.observed.lens_get_put", mayFail };
    case "lens_put_get":
      return { inputs: ["lab.source", "lab.view"], observed: "lab.observed.lens_put_get", mayFail };
    default:
      return { inputs: Array.from({ length: inputs }, () => "lab.source"), observed: "lab.observed.other", mayFail };
  }
}

export interface ShownWitness {
  source: "solver" | "empirical";
  inputs: unknown[];
  observed: unknown;
  explanation: string;
}

/**
 * The witnesses of an obligation result that may be shown: only those the reference
 * interpreter replayed (`validated`), never a raw solver model (CONTRIBUTING.md).
 */
export function shownWitnesses(r: Record<string, any>): ShownWitness[] {
  const out: ShownWitness[] = [];
  const w = r?.witness;
  if (w && w.validated === true && r.status === "COUNTEREXAMPLE") out.push({ source: "solver", inputs: w.inputs ?? [], observed: w.observed, explanation: w.explanation ?? "" });
  const e = r?.empirical?.witness;
  if (e && e.validated === true) out.push({ source: "empirical", inputs: e.inputs ?? [], observed: e.observed, explanation: e.explanation ?? "" });
  return out;
}
