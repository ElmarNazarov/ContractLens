import { describe, expect, test } from "vitest";
import { parse } from "../../lib/json";
import { cell, flatten, roles, runtimeError, shownWitnesses, witnessRows } from "../../lib/witness";

describe("witness cells", () => {
  test("Missing, null and values are different cells", () => {
    expect(cell({ $missing: true })).toEqual({ kind: "missing" });
    expect(cell(null)).toEqual({ kind: "null" });
    expect(cell("")).toEqual({ kind: "value", type: "string", text: '""' });
    expect(cell(undefined)).toEqual({ kind: "absent" });
  });

  test("decimals stay exact strings and strings stay quoted", () => {
    const v = parse('{"amount":0.10,"n":9007199254740993,"s":"0.10"}') as Record<string, unknown>;
    expect(cell(v.amount)).toEqual({ kind: "value", type: "number", text: "0.10" });
    expect(cell(v.n)).toEqual({ kind: "value", type: "number", text: "9007199254740993" });
    expect(cell(v.s)).toEqual({ kind: "value", type: "string", text: '"0.10"' });
  });

  test("flatten walks records and lists", () => {
    expect(flatten(parse('{"a":{"b":1,"c":[{"d":null},{"d":{"$missing":true}}]},"e":[],"f":{}}'))).toEqual([
      ["a.b", 1], ["a.c[0].d", null], ["a.c[1].d", { $missing: true }], ["e", []], ["f", {}],
    ]);
  });
});

describe("collision rows", () => {
  const inputs = parse('[{"amount":0.00,"currency":"EUR","order_id":"a","status":"reserved"},{"amount":0.00,"currency":"EUR","order_id":"a","status":"pending"}]') as unknown[];

  test("the differing preserved field is the only differing row", () => {
    const rows = witnessRows(inputs);
    expect(rows.map((r) => r.path)).toEqual(["amount", "currency", "order_id", "status"]);
    expect(rows.filter((r) => r.differs).map((r) => r.path)).toEqual(["status"]);
    expect(rows[0].cells[0]).toEqual({ kind: "value", type: "number", text: "0.00" });
  });

  test("Missing versus null differs; a path absent from one input is marked absent", () => {
    const rows = witnessRows([{ a: { $missing: true }, b: { c: 1 } }, { a: null, b: { $missing: true } }]);
    expect(rows.find((r) => r.path === "a")).toMatchObject({ differs: true, cells: [{ kind: "missing" }, { kind: "null" }] });
    expect(rows.find((r) => r.path === "b.c")).toMatchObject({ differs: true, cells: [{ kind: "value" }, { kind: "absent" }] });
  });

  test("a single input never differs", () => {
    expect(witnessRows([{ a: 1 }]).every((r) => !r.differs)).toBe(true);
  });
});

describe("observed outcome", () => {
  test("interpreter errors are recognised only in their exact shape", () => {
    expect(runtimeError({ error: { code: "RT_OVERFLOW", at: "/mapping/x", message: "overflow" } })).toEqual({ code: "RT_OVERFLOW", at: "/mapping/x", message: "overflow" });
    expect(runtimeError({ error: "x" })).toBeNull();
    expect(runtimeError({ error: { code: "c", message: "m" }, other: 1 })).toBeNull();
  });

  test("roles name the inputs and the outcome per theorem", () => {
    expect(roles("collision", 2)).toMatchObject({ inputs: ["lab.input1", "lab.input2"], observed: "lab.observed.collision", mayFail: false });
    expect(roles("roundtrip_left", 1)).toMatchObject({ observed: "lab.observed.roundtrip_left", mayFail: true });
    expect(roles("inverse_totality", 2).inputs).toEqual(["lab.source", "lab.view"]);
    expect(roles("inverse_totality", 1).inputs).toEqual(["lab.targetValue"]);
  });
});

describe("shown witnesses", () => {
  test("only replayed witnesses are shown; empirical ones are labelled as such", () => {
    const r = {
      status: "COUNTEREXAMPLE",
      witness: { inputs: [1], observed: 2, explanation: "x", validated: true },
      empirical: { status: "TESTED_FAIL", witness: { inputs: [3], observed: 4, explanation: "y", validated: true } },
    };
    expect(shownWitnesses(r).map((w) => w.source)).toEqual(["solver", "empirical"]);
  });

  test("an unconfirmed solver candidate is never shown", () => {
    expect(shownWitnesses({ status: "UNKNOWN", witness: { inputs: [1], observed: null, explanation: "unconfirmed candidate", validated: false } })).toEqual([]);
    expect(shownWitnesses({ status: "COUNTEREXAMPLE", witness: { inputs: [1], validated: false } })).toEqual([]);
  });
});
