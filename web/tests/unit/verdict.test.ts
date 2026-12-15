import { describe, expect, test } from "vitest";
import { displayVerdict, versionGate } from "../../lib/verdict";

const report = (over: Record<string, unknown> = {}) => ({
  semantics: "cl-sem-1",
  compiler: "0.1.0",
  solver: { name: "z3", version: "4.13.3", mode: "binary" },
  profile: { maxVectorItems: 8 },
  ...over,
});
const job = (over: Record<string, unknown> = {}) => ({
  id: "job_1",
  kind: "verification",
  state: "succeeded",
  result: { verdict: "verified", report: report() },
  ...over,
});
const ctx = { toolchain: { semantics: "cl-sem-1", compiler: "0.1.0", solver: { name: "z3", version: "4.13.3" } }, defaultMaxVectorItems: 8 };

describe("displayVerdict", () => {
  test("a current verified job is the only green verdict", () => {
    const d = displayVerdict(job(), ctx);
    expect(d.kind).toBe("verified");
    expect(d.className).toBe("v-verified");
  });

  test("server staleness (stale + staleReason) wins and is never green", () => {
    const d = displayVerdict(job({ stale: true, staleReason: "drift check drf_1", gate: { eligible: false, reason: "stale" } }), ctx);
    expect(d.kind).toBe("stale");
    expect(d.className).not.toBe("v-verified");
    expect(d.reason).toBe("drift check drf_1");
    expect(d.recorded).toBe("verified");
  });

  test("the item example: a stale reason string alone also marks the job stale", () => {
    const d = displayVerdict({ result: { verdict: "verified" }, stale: "toolchain changed" } as never, ctx);
    expect(d.kind).toBe("stale");
    expect(d.kind).not.toBe("verified");
  });

  test("stale: false from the server is trusted over the fallback", () => {
    const d = displayVerdict(job({ stale: false, staleReason: null, staleAt: 5, gate: { eligible: true, reason: null } }), ctx);
    expect(d.kind).toBe("verified");
  });

  test("fallback without server fields: staleAt from a drift check", () => {
    const d = displayVerdict(job({ staleAt: 1797770521828, staleReason: "drift check drf_2: breaking" }), ctx);
    expect(d.kind).toBe("stale");
    expect(d.reason).toBe("drift check drf_2: breaking");
  });

  test("fallback: semantics, compiler or solver of the report differ from this server", () => {
    expect(displayVerdict(job({ result: { verdict: "verified", report: report({ semantics: "cl-sem-0" }) } }), ctx)).toMatchObject({ kind: "stale", reasonKey: "stale.semantics" });
    expect(displayVerdict(job({ result: { verdict: "verified", report: report({ compiler: "0.0.9" }) } }), ctx)).toMatchObject({ kind: "stale", reasonKey: "stale.compiler" });
    expect(displayVerdict(job({ result: { verdict: "verified", report: report({ solver: { name: "z3", version: "4.12.0" } }) } }), ctx)).toMatchObject({ kind: "stale", reasonKey: "stale.solver" });
  });

  test("fallback without a toolchain does not claim a toolchain mismatch", () => {
    expect(displayVerdict(job({ result: { verdict: "verified", report: report({ compiler: "0.0.9" }) } })).kind).toBe("verified");
  });

  test("server gate not eligible keeps a verified verdict from green", () => {
    const d = displayVerdict(job({ stale: false, staleReason: null, gate: { eligible: false, reason: "proved with maxVectorItems 2" } }), ctx);
    expect(d.kind).toBe("not-gate-eligible");
    expect(d.className).not.toBe("v-verified");
    expect(d.reason).toBe("proved with maxVectorItems 2");
  });

  test("fallback gate: a vector bound below the default narrows the proved domain", () => {
    const d = displayVerdict(job({ result: { verdict: "verified", report: report({ profile: { maxVectorItems: 2 } }) } }), ctx);
    expect(d.kind).toBe("not-gate-eligible");
    expect(d.reasonKey).toBe("gate.vectorBound");
  });

  test("rejected and inconclusive verdicts keep their own classes", () => {
    expect(displayVerdict(job({ result: { verdict: "rejected" } }), ctx).className).toBe("v-rejected");
    expect(displayVerdict(job({ result: { verdict: "inconclusive" } }), ctx).className).toBe("v-inconclusive");
  });

  test("a stale rejected verdict is stale too: its counterexample may no longer apply", () => {
    expect(displayVerdict(job({ staleAt: 5, result: { verdict: "rejected" } }), ctx).kind).toBe("stale");
  });

  test("jobs without a verdict show their state", () => {
    expect(displayVerdict(job({ state: "queued", result: null }), ctx)).toMatchObject({ kind: "queued", className: "v-pending" });
    expect(displayVerdict(job({ state: "failed", result: null }), ctx)).toMatchObject({ kind: "failed", className: "v-failed" });
  });

  test("a version job listing entry (top-level verdict) with server staleness is stale", () => {
    const summary = { id: "j", kind: "verification", state: "succeeded", verdict: "verified", createdAt: "t", stale: true, staleReason: null, gate: { eligible: false, reason: "stale" } };
    expect(displayVerdict(summary, ctx)).toMatchObject({ kind: "stale", className: "v-stale", recorded: "verified" });
    expect(displayVerdict({ ...summary, stale: false, gate: { eligible: true, reason: null } }, ctx).className).toBe("v-verified");
  });

  test("an unknown verdict value is never green", () => {
    expect(displayVerdict(job({ result: { verdict: "proved-ish" } }), ctx).className).toBe("v-inconclusive");
  });
});

describe("versionGate", () => {
  test("eligible when some verification job displays as verified", () => {
    expect(versionGate([job({ result: { verdict: "rejected" } }), job()], ctx)).toBe(true);
  });
  test("not eligible when every verified job is stale or narrowed", () => {
    expect(versionGate([job({ staleAt: 1 }), job({ gate: { eligible: false, reason: "x" }, stale: false })], ctx)).toBe(false);
    expect(versionGate([], ctx)).toBe(false);
  });
  test("compile jobs do not count", () => {
    expect(versionGate([{ kind: "compile", state: "succeeded", result: {} }], ctx)).toBe(false);
  });
});
