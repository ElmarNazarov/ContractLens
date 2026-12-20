// Models of the analysis screens: the field graph and its states, drift severities and the
// hop a composition loses information at (CL-FR-25, CL-FR-26, CL-FR-32, CL-NFR-17, CL-NFR-19).
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, test } from "vitest";
import { handoffGaps, losses, nothingLost } from "@/lib/composition";
import { bySeverity, defaultPair, driftTotals, impactCounts, IMPACTS, impactOf } from "@/lib/drift";
import { entityOf, FIELD_STATES, fieldGraph, leavesOf, pickJob, stateCounts, writesOf } from "@/lib/fieldGraph";
import messages from "@/lib/messages.json";

const str = { kind: "string" };
const f = (name: string, type: object = str, required = true) => ({ name, type, required, nullable: false });
const rec = (...fields: object[]) => ({ kind: "record", closed: true, fields });
const field = (path: string) => ({ op: "field", path });

const source = {
  entities: {
    Order: rec(
      f("id"), f("status", { kind: "enum", values: ["a", "b"] }), f("note", str, false), f("secret"),
      f("buyer", { kind: "ref", name: "Party" }),
      f("items", { kind: "vector", item: rec(f("sku"), f("qty", { kind: "int" })) }),
    ),
    Party: rec(f("name"), f("email")),
  },
};
const target = {
  entities: {
    Invoice: rec(
      f("ref"), f("state"), f("source"), f("customer", rec(f("name"), f("email"))),
      f("lines", { kind: "vector", item: rec(f("code"), f("label", str, false)) }), f("extra", str, false),
    ),
  },
};
const spec = {
  source: "erp#Order",
  target: { schema: "acc", entity: "Invoice" },
  mode: "preserve_selected",
  preserve: ["id", "status", "buyer"],
  mapping: {
    ref: { op: "concat", parts: [{ op: "lit", value: "X" }, field("id")] },
    state: { op: "map_enum", value: field("status"), cases: { a: "o", b: "o" } },
    source: { op: "lit", value: "erp" },
    customer: field("buyer"),
    lines: { op: "vmap", value: field("items"), body: { op: "record", fields: { code: { op: "get", value: { op: "item" }, path: "sku" } } } },
  },
};
const PLAN = ["domain_sat", "totality", "target_validity", "collision:buyer", "collision:id", "collision:status"];
const result = (id: string, status: string, more: object = {}) => ({ id, kind: id.split(":")[0], status, ...more });
const witness = { inputs: [{}, {}], observed: {}, explanation: "x", validated: true };
const job = (over: object = {}, results = [
  result("domain_sat", "PROVED"), result("collision:id", "PROVED"), result("collision:buyer", "PROVED"),
  result("collision:status", "COUNTEREXAMPLE", { witness }),
]) => ({
  id: "job_1", kind: "verification", state: "succeeded", stale: false, gate: { eligible: false, reason: "rejected" },
  input: { versionIds: ["v"] }, result: { verdict: "rejected", report: { profile: { maxVectorItems: 8 }, results } }, ...over,
});
const graph = (j: object | null, s: object = spec) => fieldGraph({ spec: s, source, target, plan: PLAN, job: j });
const states = (j: object | null, s: object = spec) => Object.fromEntries(graph(j, s).sources.map((r) => [r.label, r.state]));

describe("field graph: structure", () => {
  test("leaves flatten records, references and lists of records", () => {
    const { leaves } = leavesOf(entityOf("erp#Order", source), source.entities);
    expect(leaves.map((l) => l.label)).toEqual(["id", "status", "note", "secret", "buyer.name", "buyer.email", "items[].sku", "items[].qty"]);
    expect(leaves.find((l) => l.label === "note")!.required).toBe(false);
  });

  test("a reference cycle ends in an opaque leaf", () => {
    const entities = { Node: rec(f("id"), f("next", { kind: "ref", name: "Node" })) };
    const { leaves } = leavesOf(entityOf("x", { entities }), entities);
    expect(leaves.map((l) => [l.label, l.opaque])).toEqual([["id", false], ["next.id", false], ["next.next", true]]);
  });

  test("edges follow the mapping document, copied records field by field", () => {
    const g = graph(null);
    const edges = g.edges.map((e) => `${g.sources[e.from].label} > ${g.targets[e.to].label}`);
    expect(edges.sort()).toEqual([
      "buyer.email > customer.email", "buyer.name > customer.name", "id > ref", "items[].sku > lines[].code", "status > state",
    ]);
    expect(g.sources.find((r) => r.label === "status")!.targets).toEqual([{ label: "state", ops: ["map_enum"] }]);
    expect(g.sources.find((r) => r.label === "items[].qty")!.targets).toEqual([]);
    const t = Object.fromEntries(g.targets.map((r) => [r.label, r]));
    expect(t.source).toMatchObject({ written: true, sources: [] });
    expect(t.extra.written).toBe(false);
    expect(t["lines[].label"].written).toBe(false);
  });

  test("fields read inside the cases of a union count as reads", () => {
    const w = writesOf({
      mapping: {
        tail: { op: "match_tag", value: field("pay"), cases: { card: { op: "get", value: { op: "item" }, path: "last4" } }, default: field("note") },
      },
    });
    const reads = w[0].reads.map((r) => `${r.path.join(".")} ${r.ops.join(",")}`);
    expect(reads).toContain("pay match_tag");
    expect(reads).toContain("pay.last4 match_tag");
    expect(reads).toContain("note match_tag");
  });

  test("operators are listed from the source to the target, and predicates count as reads", () => {
    const w = writesOf({
      mapping: {
        cents: { op: "to_string", value: { op: "exact_minor_units", value: field("amount"), scale: 2 } },
        names: { op: "vmap", body: { op: "get", value: { op: "item" }, path: "name" }, value: { op: "filter", value: field("items"), pred: { op: "eq", a: { op: "get", value: { op: "item" }, path: "kind" }, b: { op: "lit", value: "x" } }, loss: "l" } },
        first: { op: "get", path: "sku", value: { op: "index", value: field("items"), index: 0 } },
        sum: { op: "fold", value: field("items"), init: field("base"), body: { op: "add", a: { op: "acc" }, b: { op: "get", value: { op: "item" }, path: "qty" } }, loss: "l" },
      },
    });
    const reads = Object.fromEntries(w.map((x) => [x.path.join("."), x.reads.map((r) => `${r.path.join(".")}|${r.ops.join(">")}`)]));
    expect(reads.cents).toEqual(["amount|exact_minor_units>to_string"]);
    expect(reads.first).toEqual(["items.[].sku|index"]);
    expect(reads.names).toContain("items.[].name|filter>vmap");
    expect(reads.names.some((r) => r.startsWith("items.[].kind|"))).toBe(true);
    expect(reads.sum.map((r) => r.split("|")[0])).toEqual(["base", "items.[].qty"]);
  });
});

describe("field graph: states", () => {
  test("proved, lost, used and unmapped fields differ", () => {
    expect(states(job())).toEqual({
      id: "preserved", status: "lossy", note: "unmapped", secret: "unmapped",
      "buyer.name": "preserved", "buyer.email": "preserved", "items[].sku": "used", "items[].qty": "unmapped",
    });
    expect(stateCounts(graph(job()).sources).map((c) => c.n).reduce((a, b) => a + b)).toBe(8);
    const status = graph(job()).sources.find((r) => r.label === "status")!;
    expect(status.obligations).toEqual([expect.objectContaining({ id: "collision:status", witness: true, className: "t-COUNTEREXAMPLE" })]);
  });

  const weaker: Array<[string, object | null, string]> = [
    ["without a verification", null, "graph.whyNotVerified"],
    ["from a stale job", job({ stale: true, staleReason: "drift" }), "graph.whyStale"],
    ["from a narrowed profile", job({ result: { verdict: "verified", report: { profile: { maxVectorItems: 2 }, results: PLAN.map((id) => result(id, "PROVED")) } } }), "graph.whyNarrowed"],
    ["from a narrowed proof", job({}, PLAN.map((id) => result(id, "PROVED", { narrowed: ["items <= 4"] }))), "graph.whyNarrowed"],
    ["UNKNOWN", job({}, PLAN.map((id) => result(id, "UNKNOWN", { empirical: { status: "TESTED_PASS", samples: 9 } }))), "graph.whyUnknown"],
    ["with no result for the obligation", job({}, [result("domain_sat", "UNKNOWN")]), "graph.whyNotVerified"],
  ];
  test.each(weaker)("never preserved %s", (_, j, why) => {
    const g = graph(j);
    expect(g.sources.some((r) => r.state === "preserved" || r.state === "equivalent")).toBe(false);
    const id = g.sources.find((r) => r.label === "id")!;
    expect([id.state, id.whyKey]).toEqual(["unproved", why]);
    for (const o of [...g.sources.flatMap((r) => r.obligations), ...g.whole]) expect(o.className, o.id).not.toBe("t-PROVED");
  });

  test("a loss found by sampling is a loss", () => {
    const j = job({}, PLAN.map((id) => result(id, id === "collision:id" ? "UNKNOWN" : "PROVED", id === "collision:id" ? { empirical: { status: "TESTED_FAIL", samples: 5, witness } } : {})));
    expect(states(j).id).toBe("lossy");
  });

  test("a broken declared relation is a loss even when the field stays distinct", () => {
    const j = (status: string) => job({}, [...PLAN.map((id) => result(id, "PROVED")), result("relation:id", status, status === "COUNTEREXAMPLE" ? { witness } : {}), result("invariant:total", "PROVED")]);
    expect(states(j("PROVED")).id).toBe("preserved");
    expect(states(j("UNKNOWN")).id).toBe("unproved");
    expect(states(j("COUNTEREXAMPLE")).id).toBe("lossy");
    expect(graph(j("PROVED")).whole.map((o) => o.id)).toEqual(["domain_sat", "totality", "target_validity", "invariant:total"]);
  });

  test("an approved equivalence is not plain preservation", () => {
    const j = job({}, PLAN.map((id) => result(id, "PROVED")));
    const s = { ...spec, preserve: ["id", "buyer", { path: "status", equiv: [["a", "b"]] }] };
    expect(states(j, s)).toMatchObject({ status: "equivalent", id: "preserved" });
  });

  test("accepted loss and the complement are named", () => {
    expect(states(job(), { ...spec, lossPolicy: { allow: ["note"] }, complement: { fields: ["secret"], key: "id" } })).toMatchObject({ note: "allowed", secret: "retained" });
  });

  test("the newest current job describes the version, else the newest one", () => {
    const j = (id: string, over: object) => ({ id, kind: "verification", state: "succeeded", verdict: "verified", stale: false, gate: { eligible: true, reason: null }, ...over });
    expect(pickJob([j("a", {}), j("b", { stale: true }), j("c", { state: "running" })])!.id).toBe("a");
    expect(pickJob([j("a", {}), j("b", { verdict: "rejected", gate: { eligible: false, reason: "rejected" } })])!.id).toBe("b");
    expect(pickJob([j("a", {}), j("b", { gate: { eligible: false, reason: "narrowed" } })])!.id).toBe("a");
    expect(pickJob([j("a", { stale: true }), j("b", { stale: true })])!.id).toBe("b");
    expect(pickJob([j("a", { kind: "compile" })])).toBeNull();
  });
});

describe("drift", () => {
  const changes = ["neutral", "widening", "breaking", "reverify", "narrowing", "breaking"].map((impact, i) => ({ impact, path: `p${i}` }));

  test("changes are ordered worst first and keep the server order within a class", () => {
    expect(bySeverity(changes).map((c) => c.path)).toEqual(["p2", "p5", "p4", "p1", "p3", "p0"]);
    expect(impactCounts(changes)[0]).toEqual({ impact: "breaking", n: 2 });
  });

  test("an unknown severity asks for re-verification", () => {
    expect(impactOf({ impact: "something_new" })).toBe("reverify");
  });

  test("defaults and totals", () => {
    expect(defaultPair([{ id: "r1" }])).toBeNull();
    expect(defaultPair([{ id: "r1" }, { id: "r2" }, { id: "r3" }])).toEqual({ from: "r2", to: "r3" });
    expect(driftTotals({ affectedMappingVersions: [{ status: "breaking", staleJobs: ["a", "b"], staleBundles: ["c"] }, { status: "reverify", staleJobs: [] }] }))
      .toEqual({ mappings: 2, breaking: 1, staleJobs: 2, staleBundles: 1 });
    expect(driftTotals({})).toEqual({ mappings: 0, breaking: 0, staleJobs: 0, staleBundles: 0 });
  });
});

describe("composition", () => {
  const lost = (hop: string) => ({ ...witness, explanation: `two legal inputs differ in preserved field 'channel' but produce the same target${hop}` });

  test("the hop comes from the verifier's explanation", () => {
    const l = losses([
      result("collision:channel", "COUNTEREXAMPLE", { witness: lost("; first lost at hop 2 of 2") }),
      result("collision@stage1:channel", "COUNTEREXAMPLE", { witness: lost("") }),
      result("collision:amount", "PROVED"),
    ], 2);
    expect(l).toMatchObject([{ path: "channel", hop: 2, declaredAt: 1, sampled: false }, { path: "channel", hop: null, declaredAt: 2 }]);
  });

  test("text inside a value cannot name a hop of another chain", () => {
    const l = losses([result("collision:x", "COUNTEREXAMPLE", { witness: lost(' ("; first lost at hop 1 of 9")') })], 2);
    expect(l[0].hop).toBeNull();
  });

  test("a failing input names the hop that rejected it; an unreplayed witness is not shown", () => {
    const l = losses([
      result("totality", "COUNTEREXAMPLE", { witness: { ...witness, observed: { error: { code: "E_DOMAIN", at: "stage1:/total", message: "m" } } } }),
      result("collision:x", "COUNTEREXAMPLE", { witness: { ...witness, validated: false } }),
    ], 3);
    expect(l).toMatchObject([{ obligation: "totality", path: null, hop: 2 }]);
  });

  test("hand-off gaps and the no-loss rule", () => {
    const v = (a: string, b: string) => ({ sourceSchemaRevisionId: a, targetSchemaRevisionId: b });
    expect(handoffGaps([v("a", "b"), v("b", "c"), v("x", "y")])).toEqual([3]);
    expect(handoffGaps([v("a", "b"), undefined])).toEqual([]);
    expect(nothingLost([result("collision:a", "PROVED")])).toBe(true);
    expect(nothingLost([result("collision:a", "PROVED", { narrowed: ["n"] })])).toBe(false);
    expect(nothingLost([result("collision:a", "UNKNOWN")])).toBe(false);
    expect(nothingLost([result("totality", "PROVED")])).toBe(false);
  });
});

describe("messages", () => {
  const en = messages.en as Record<string, string>;
  const web = join(__dirname, "..", "..");
  const repo = join(web, "..");

  test("every change kind, severity, role and field state is translated", () => {
    const drift = readFileSync(join(repo, "crates", "import", "src", "drift.rs"), "utf8");
    const kinds = new Set([...drift.matchAll(/"([a-z]+(?:_[a-z]+)*_(?:added|removed|changed|incomplete))"/g)].map((m) => m[1]));
    expect(kinds.size).toBeGreaterThan(20);
    for (const k of kinds) expect(en).toHaveProperty([`drift.kind.${k}`]);
    const openapi = JSON.parse(readFileSync(join(repo, "schemas", "openapi.json"), "utf8"));
    const item = openapi.components.schemas.DriftCheck.properties.affectedMappingVersions.items.properties;
    expect([...IMPACTS].sort()).toEqual([...item.impactedObligations.items.properties.impact.enum].sort());
    for (const i of IMPACTS) expect(en).toHaveProperty([`drift.impact.${i}`]);
    for (const s of item.status.enum) expect(en).toHaveProperty([`drift.status.${s}`]);
    for (const r of ["source", "target", "source/target"]) expect(en).toHaveProperty([`drift.role.${r}`]);
    for (const s of FIELD_STATES) expect(en).toHaveProperty([`graph.state.${s}`]);
  });

  test("every key in a string literal exists, and every key is used", () => {
    const files: string[] = [];
    const walk = (d: string) => readdirSync(d).forEach((x) => { const p = join(d, x); if (statSync(p).isDirectory()) walk(p); else if (/\.tsx?$/.test(p)) files.push(readFileSync(p, "utf8")); });
    walk(join(web, "app"));
    walk(join(web, "lib"));
    const src = files.join("\n");
    const used = new Set([...src.matchAll(/"((?:drift|compose|graph)\.[A-Za-z0-9_.]+)"/g)].map((m) => m[1]));
    for (const k of used) expect(en).toHaveProperty([k]);
    const built = /^(drift\.(kind|impact|role)|graph\.state)\./;
    const unused = Object.keys(en).filter((k) => /^(drift|compose|graph)\./.test(k) && !built.test(k) && !used.has(k));
    expect(unused).toEqual([]);
  });
});
