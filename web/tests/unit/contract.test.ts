// The contract model and the text edit behind the contract editor (CL-FR-10, CL-FR-18):
// weakenings follow the server's rules, and an edit changes contract sections only.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, test } from "vitest";
import { approvedBase, changedSections, compareDecimal, contractDiff, contractOf, contractProblems, OTHER_KINDS, savedAsIntended, sectionsOf, specWith, WEAKENING_KINDS, weakenings } from "@/lib/contract";
import { replaceSections } from "@/lib/contractText";
import { parse } from "@/lib/json";
import messages from "@/lib/messages.json";

const spec = (extra: object = {}) => ({
  apiVersion: "contractlens.io/v1", name: "m", source: "a#A", target: "b#B", mode: "preserve_selected", domain: {}, targetDomain: {}, preserve: [],
  mapping: { x: { op: "field", path: "x" } }, lossPolicy: { allow: [], prohibited: [], complement: "disabled" }, ...extra,
});
const kinds = (a: object | null, b: object) => weakenings(a, b).map((w) => w.kind);

describe("weakenings (crates/core/src/weakening.rs)", () => {
  test("the kinds are exactly the server's, and every one is translated", () => {
    const rs = readFileSync(join(__dirname, "../../../crates/core/src/weakening.rs"), "utf8");
    const server = [...rs.matchAll(/WeakeningKind::\w+ => "([a-z_]+)"/g)].map((m) => m[1]);
    expect([...WEAKENING_KINDS].sort()).toEqual(server.sort());
    for (const lang of ["en", "ru"] as const) {
      const m = messages[lang] as Record<string, string>;
      for (const k of [...WEAKENING_KINDS, ...OTHER_KINDS]) expect(m, k).toHaveProperty([`approvals.change.${k}`]);
      for (const k of WEAKENING_KINDS.filter((x) => x !== "mode_changed")) expect(m, k).toHaveProperty([`approvals.tighter.${k}`]);
    }
  });

  test("declared relations and invariants follow the server's rules", () => {
    const eq = (x: string) => ({ op: "eq", a: { op: "field", path: `out.${x}` }, b: { op: "field", path: `src.${x}` } });
    const plain = spec({ preserve: ["x"] });
    const exact = spec({ preserve: [{ path: "x", to: "x" }] });
    expect(kinds(plain, exact)).toEqual([]);
    expect(kinds(exact, spec({ preserve: [{ path: "x", to: "x", relation: "exact" }] }))).toEqual([]);
    expect(kinds(exact, plain)).toEqual(["relation_removed"]);
    expect(kinds(exact, spec({ preserve: [{ path: "x", to: "y" }] }))).toEqual(["relation_changed"]);
    expect(kinds(exact, spec({ preserve: [{ path: "x", to: "x", relation: { minorUnits: 2 } }] }))).toEqual(["relation_changed"]);
    const inv = (name: string, f: string) => spec({ preserve: ["x"], invariants: [{ name, expr: eq(f) }] });
    expect(kinds(plain, inv("same", "x"))).toEqual([]);
    expect(kinds(inv("same", "x"), plain)).toEqual(["invariant_removed"]);
    expect(kinds(inv("same", "x"), inv("same", "y"))).toEqual(["invariant_changed"]);
    expect(kinds(inv("same", "x"), inv("renamed", "x"))).toEqual([]);
  });

  test("saving an edited contract keeps declared relations", () => {
    const s = spec({ preserve: ["id", { path: "amount", to: "cents", relation: { minorUnits: 2 } }, { path: "name", to: "name" }] });
    expect(sectionsOf(contractOf(s)).preserve).toEqual(s.preserve);
  });

  test("an identical contract weakens nothing; with no approval every assumption counts", () => {
    const s = spec({
      preserve: ["id", { path: "status", equiv: [["a", "b"]], tolerance: "0.01" }], domain: { amount: { min: "0" } },
      lossPolicy: { allow: ["memo"], prohibited: ["id"], complement: "enabled" }, complement: { fields: ["w"], key: "id", allowSensitive: true },
    });
    expect(kinds(s, s)).toEqual([]);
    expect(kinds(null, s).sort()).toEqual(["complement_enabled", "complement_field_added", "complement_sensitive_allowed", "domain_narrowed", "equivalence_widened", "loss_allowed", "tolerance_widened"]);
  });

  test("each weakening is found, and its reverse is stricter", () => {
    const cases: Array<[object, object, string]> = [
      [{ preserve: ["id"] }, {}, "preserve_removed"],
      [{ preserve: ["s"] }, { preserve: [{ path: "s", equiv: [["a", "b"]] }] }, "equivalence_widened"],
      [{ preserve: [{ path: "s", tolerance: "0.01" }] }, { preserve: [{ path: "s", tolerance: "0.02" }] }, "tolerance_widened"],
      [{ domain: { a: { max: "10" } } }, { domain: { a: { max: "9.99" } } }, "domain_narrowed"],
      [{ targetDomain: { a: {} } }, { targetDomain: { a: { required: true } } }, "target_domain_narrowed"],
      [{}, { lossPolicy: { allow: ["m"] } }, "loss_allowed"],
      [{ preserve: ["id"], lossPolicy: { prohibited: ["id"] } }, { preserve: ["id"] }, "prohibition_removed"],
      [{}, { lossPolicy: { complement: "enabled" } }, "complement_enabled"],
      [{ complement: { fields: ["a"], ttlSeconds: 10 } }, { complement: { fields: ["a"] } }, "complement_retention_extended"],
    ];
    for (const [a, b, kind] of cases) {
      expect(kinds(spec(a), spec(b)), kind).toEqual([kind]);
      expect(contractDiff(spec(b), spec(a)).map((c) => [c.effect, c.kind]), `reverse of ${kind}`).toEqual([["strengthens", kind]]);
    }
    expect(kinds(spec(), spec({ mode: "bijective" }))).toEqual(["mode_changed"]);
  });

  test("a bound that cannot be compared counts as a weakening, in both directions", () => {
    const a = spec({ domain: { x: { min: "abc" } } });
    const b = spec({ domain: { x: { min: "abd" } } });
    expect(contractDiff(a, b).map((c) => c.effect)).toEqual(["weakens"]);
    expect(contractDiff(b, a).map((c) => c.effect)).toEqual(["weakens"]);
  });

  test("every domain rule key is compared, minor units as exact amounts", () => {
    const d = (rule: object) => spec({ domain: { amount: rule } });
    const base = d({ decimalScale: 2, minMinor: 0, maxMinor: 10000 });
    expect(kinds(d({ required: true }), d({ required: true, closed: true }))).toEqual(["domain_narrowed"]);
    expect(kinds(base, d({ decimalScale: 2, minMinor: -5, maxMinor: 10001 }))).toEqual([]);
    expect(kinds(base, d({ decimalScale: 3, minMinor: 0, maxMinor: 100000 }))).toEqual([]);
    for (const r of [{ decimalScale: 1, minMinor: 0, maxMinor: 1000 }, { decimalScale: 2, minMinor: 1, maxMinor: 10000 }, { decimalScale: 2, minMinor: 0, maxMinor: 9999 }, { decimalScale: 3, minMinor: 0, maxMinor: 10000 }]) {
      expect(kinds(base, d(r)), JSON.stringify(r)).toEqual(["domain_narrowed"]);
    }
  });

  test("a new or looser join is a declared loss", () => {
    const j = (extra: object) => spec({ mapping: { x: { op: "join", left: { op: "field", path: "a" }, right: { op: "field", path: "b" }, on: { left: "id", right: "id" }, max_matches: 2, keep_unmatched: true, loss: "unmatched b", ...extra } } });
    expect(kinds(spec(), j({}))).toEqual(["join_loss_declared"]);
    expect(kinds(j({}), j({ max_matches: 5 }))).toEqual([]);
    for (const e of [{ loss: "other" }, { keep_unmatched: false }, { max_matches: 1 }]) expect(kinds(j({}), j(e)), JSON.stringify(e)).toEqual(["join_loss_declared"]);
  });

  test("a domain rule the server does not compare is left to a person, never hidden", () => {
    // Every key of today is compared; one added later must still be shown to a person.
    const d = contractDiff(spec(), spec({ domain: { amount: { keyOfALaterVersion: "x" } } }));
    expect(d.map((c) => [c.effect, c.kind, c.at])).toEqual([["check", "rule", "/domain/amount"]]);
  });

  test("decimals are compared exactly", () => {
    expect(compareDecimal("0.10", "0.1")).toBe(0);
    expect(compareDecimal("9007199254740993", "9007199254740992")).toBe(1);
    expect(compareDecimal("-1e2", "-99.5")).toBe(-1);
    expect(compareDecimal("x", "1")).toBeNull();
  });

  test("the base is the newest approval that was not revoked", () => {
    expect(approvedBase([{ id: "v1", approvedAt: 1 }, { id: "v3", approvedAt: 3, revokedAt: 4 }, { id: "v2", approvedAt: 2 }])?.id).toBe("v2");
    expect(approvedBase([])).toBeNull();
  });
});

const TEXT = `# Order to invoice
apiVersion: contractlens.io/v1
name: m   # keep me
source: a#A
target: b#B
mode: lens
preserve:
  - order_id # the business key
  - status
# expressions
mapping:
  x: {op: field, path: x}   # odd   spacing
`;

describe("contract text", () => {
  test("only the changed section is rewritten; lost comments are reported", () => {
    const r = replaceSections(TEXT, { preserve: ["order_id", { path: "status", equiv: [["pending", "on hold, b"], ["null", "1"]], rationale: 'Both mean "open"' }] });
    if (!r.ok) throw new Error(r.key);
    const want = 'preserve:\n  - order_id\n  - path: status\n    equiv:\n      - [pending, "on hold, b"]\n      - ["null", "1"]\n    rationale: "Both mean \\"open\\""\n';
    expect(r.text).toBe(TEXT.replace("preserve:\n  - order_id # the business key\n  - status\n", want));
    expect(r.lostComments).toEqual(["# the business key"]);
  });

  test("missing sections are added before the expressions, null removes one", () => {
    const added = replaceSections(TEXT, { lossPolicy: { allow: ["memo"], complement: "enabled" }, complement: { fields: ["w"], key: "order_id", ttlSeconds: 60 } });
    if (!added.ok) throw new Error(added.key);
    expect(added.text).toContain("# expressions\nlossPolicy:\n  allow: [memo]\n  complement: enabled\ncomplement:\n  fields: [w]\n  key: order_id\n  ttlSeconds: 60\nmapping:\n");
    expect(replaceSections(added.text, { complement: null, lossPolicy: null })).toEqual({ ok: true, text: TEXT, lostComments: [] });
  });

  test("JSON documents and CRLF files keep their form", () => {
    const json = '{"name": "m", "preserve": ["a"], "mapping": {"x": 1}}';
    const r = replaceSections(json, { preserve: ["a", "b"], lossPolicy: { allow: ["c"] } });
    expect(r.ok && JSON.parse(r.text)).toEqual({ name: "m", preserve: ["a", "b"], mapping: { x: 1 }, lossPolicy: { allow: ["c"] } });
    const gone = replaceSections(json, { preserve: null });
    expect(gone.ok && JSON.parse(gone.text)).toEqual({ name: "m", mapping: { x: 1 } });
    const crlf = replaceSections(TEXT.replaceAll("\n", "\r\n"), { preserve: ["order_id"], lossPolicy: { allow: ["c"] } });
    expect(crlf.ok).toBe(true);
    expect(crlf.ok && /[^\r]\n/.test(crlf.text)).toBe(false);
  });

  test("a document with another shape is refused, not guessed", () => {
    for (const bad of ["", "- a\n- b\n", "a: 1\n---\nb: 2\n", "a: &x 1\nb: 2\n", "a: 1\na: 2\n", "a: [1\n"]) {
      expect(replaceSections(bad, { preserve: ["x"] }), bad).toMatchObject({ ok: false });
    }
  });
});

describe("editing a contract", () => {
  const base = parse('{"mode":"lens","preserve":["id"],"mapping":{},"complement":{"fields":["w"],"key":"id","allowSensitive":false,"ttlSeconds":9007199254740993},"lossPolicy":{"allow":[],"prohibited":[],"complement":"enabled"}}') as Record<string, unknown>;

  test("an unchanged contract changes no section, and exact numbers survive", () => {
    const c = contractOf(base);
    expect(changedSections(c, contractOf(base))).toEqual({});
    const r = replaceSections("mode: lens\ncomplement: {fields: [w]}\n", changedSections(c, { ...c, complement: { ...c.complement!, fields: ["w", "n"] } }));
    expect(r.ok && r.text).toBe("mode: lens\ncomplement:\n  fields: [w, \"n\"]\n  key: id\n  ttlSeconds: 9007199254740993\n");
  });

  test("a saved revision is compared with what was entered", () => {
    const c = { ...contractOf(base), rationale: "agreed" };
    expect(savedAsIntended(base, c, specWith(base, c))).toBe(true);
    expect(savedAsIntended(base, c, base)).toBe(false);
    expect(savedAsIntended(base, c, { ...specWith(base, c), mode: "bijective" })).toBe(false);
  });

  test("unusable contracts are named before saving", () => {
    const c = contractOf(base);
    expect(contractProblems(c)).toEqual([]);
    expect(contractProblems({ ...c, complementStorage: false }).map((p) => p.key)).toEqual(["policy.storageOff"]);
    expect(contractProblems({ ...c, preserve: [{ path: "a..b", equiv: [["x"], ["x"]], tolerance: "1,5", rationale: "" }] }).map((p) => p.key)).toEqual(["policy.badPath", "policy.badTolerance", "policy.valueTwice"]);
  });
});
