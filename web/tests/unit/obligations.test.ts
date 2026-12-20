import { describe, expect, test } from "vitest";
import { counts, customBounds, groupByKind, rowView, stageOf } from "../../lib/obligations";

const results = [
  { id: "domain_sat", kind: "domain_sat", status: "PROVED" },
  { id: "totality", kind: "totality", status: "PROVED", narrowed: ["lists bounded to 8 items"] },
  { id: "collision:a", kind: "collision", status: "PROVED", overApproximated: ["pattern ^x$ over-approximated"] },
  { id: "collision:b", kind: "collision", status: "COUNTEREXAMPLE", empirical: { status: "TESTED_FAIL", samples: 10 } },
  { id: "collision@stage1:c", kind: "collision", status: "UNKNOWN", reason: "op concat is outside the proof fragment" },
];

describe("obligation rows", () => {
  test("a PROVED row with a narrowed scope is amber with a scope marker, not green", () => {
    const v = rowView(results[1]);
    expect(v.className).toBe("t-PROVED-scoped");
    expect(v.className).not.toBe("t-PROVED");
    expect(v.statusKey).toBe("status.PROVED_SCOPED");
    expect(v.scoped).toBe(true);
  });

  test("over-approximated constraints add a scope marker", () => {
    const v = rowView(results[2]);
    expect(v.scoped).toBe(true);
    expect(v.overApproximated).toHaveLength(1);
  });

  test("plain PROVED stays green; unknown statuses are never green", () => {
    expect(rowView(results[0])).toMatchObject({ className: "t-PROVED", scoped: false });
    expect(rowView({ id: "x", status: "WHATEVER" }).className).toBe("t-UNKNOWN");
  });

  test("stages of a composition are read from the id", () => {
    expect(stageOf("collision@stage1:c")).toBe(1);
    expect(stageOf("roundtrip_left@stage0")).toBe(0);
    expect(stageOf("collision:a")).toBeNull();
  });
});

describe("grouping", () => {
  test("results are grouped by theorem in plan order with counts", () => {
    const g = groupByKind(results);
    expect(g.map((x) => x.kind)).toEqual(["domain_sat", "totality", "collision"]);
    expect(g[2].counts).toEqual({ PROVED: 1, COUNTEREXAMPLE: 1, UNKNOWN: 1 });
  });

  test("summary counts keep narrowed proofs and sampled tests apart", () => {
    expect(counts(results)).toEqual({ proved: 2, provedScoped: 1, counterexample: 1, unknown: 1, notApplicable: 0, invalidDomain: 0, testedPass: 0, testedFail: 1 });
  });
});

describe("profile", () => {
  test("bounds that differ from the default are reported as user-selected", () => {
    const def = { maxVectorItems: 8, timeoutMs: 60000, memoryMb: 1024, maxObligations: 100, totalBudgetMs: 1800000 };
    expect(customBounds({ ...def, maxVectorItems: 2 }, def)).toEqual(["maxVectorItems"]);
    expect(customBounds(def, def)).toEqual([]);
    expect(customBounds(undefined, def)).toEqual([]);
  });
});
