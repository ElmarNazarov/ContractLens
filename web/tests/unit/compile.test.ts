import { describe, expect, test } from "vitest";
import { checkFixtures, decodePreview, gatingJob, previewable, testView } from "../../lib/compile";
import { checkProfile } from "../../lib/profile";
import { isTerminal, jobRefetchInterval } from "../../lib/jobs";

describe("artifact preview", () => {
  test("python and TypeScript sources preview; wasm shows digest and size only", () => {
    expect(previewable({ path: "ts/index.mjs", target: "typescript", size: 6182 })).toBe(true);
    expect(previewable({ path: "ts/index.d.ts", target: "typescript", size: 10 })).toBe(true);
    expect(previewable({ path: "python/mapping/__init__.py", target: "python", size: 10 })).toBe(true);
    expect(previewable({ path: "ts/runtime.wasm", target: "typescript", size: 10 })).toBe(false);
    expect(previewable({ path: "wasm/mapping.wasm", target: "wasm", size: 10 })).toBe(false);
    expect(previewable({ path: "ts/index.mjs", target: "typescript", size: 50 * 1024 * 1024 })).toBe(false);
  });

  test("binary content is not previewed; long text is cut on a character boundary", () => {
    expect(decodePreview(new Uint8Array([0x00, 0x61, 0x73, 0x6d]))).toBeNull();
    expect(decodePreview(new Uint8Array([0xff, 0xfe]))).toBeNull();
    const bytes = new TextEncoder().encode("abécd");
    expect(decodePreview(bytes, 3)).toEqual({ text: "ab", truncated: true });
    expect(decodePreview(bytes)).toEqual({ text: "abécd", truncated: false });
  });

  test("the gating verification job is linked", () => {
    expect(gatingJob({ result: { verificationJobId: "job_a" } })).toBe("job_a");
    expect(gatingJob({ input: { verificationJobId: "job_b" }, result: null })).toBe("job_b");
    expect(gatingJob({ input: {} })).toBeNull();
  });
});

describe("synthetic test", () => {
  test("TestReport is summarised; any failure or mismatch is not ok", () => {
    expect(testView({ fixturesPassed: 1, fixturesFailed: [], differentialCases: 51, differentialMismatches: [], backend: "wasm+interpreter" })).toEqual({
      passed: 1, failed: [], cases: 51, mismatches: [], backend: "wasm+interpreter", ok: true,
    });
    expect(testView({ fixturesPassed: 0, fixturesFailed: ["one: got {}"], differentialCases: 0, differentialMismatches: [] }).ok).toBe(false);
  });

  test("fixtures must be an array of {name, input, expect?, expectError?}", () => {
    expect(checkFixtures([{ name: "a", input: {} }])).toMatchObject({ ok: true });
    expect(checkFixtures({})).toMatchObject({ ok: false, key: "test.fixturesNotArray" });
    expect(checkFixtures([{ input: {} }])).toMatchObject({ ok: false, key: "test.fixtureShape" });
    expect(checkFixtures([{ name: "a", input: 1, extra: 2 }])).toMatchObject({ ok: false, key: "test.fixtureField", vars: { field: "extra" } });
  });
});

describe("verify profile", () => {
  const def = { maxVectorItems: 8, timeoutMs: 60000, memoryMb: 1024, maxObligations: 100, totalBudgetMs: 1800000 };
  const ceiling = { maxVectorItems: 64, timeoutMs: 600000, memoryMb: 8192, maxObligations: 1000, totalBudgetMs: 7200000 };

  test("the default profile is valid and not custom", () => {
    expect(checkProfile(def, ceiling, def, 2000)).toEqual({ errors: [], narrowsDomain: false, custom: [] });
  });

  test("bounds above the server ceiling are refused before the request", () => {
    const c = checkProfile({ ...def, maxVectorItems: 65 }, ceiling, def);
    expect(c.errors).toEqual([{ field: "maxVectorItems", key: "verify.errCeiling", vars: { field: "maxVectorItems", max: "64" } }]);
  });

  test("a smaller vector bound narrows the proved domain and is user-selected", () => {
    expect(checkProfile({ ...def, maxVectorItems: 2 }, ceiling, def)).toMatchObject({ narrowsDomain: true, custom: ["maxVectorItems"], errors: [] });
  });

  test("non-integer, zero and too many samples are refused", () => {
    expect(checkProfile({ ...def, timeoutMs: 0 }, ceiling, def).errors[0].key).toBe("verify.errPositive");
    expect(checkProfile({ ...def, memoryMb: 1.5 }, ceiling, def).errors[0].key).toBe("verify.errPositive");
    expect(checkProfile(def, ceiling, def, 20001).errors[0].key).toBe("verify.errSamples");
  });
});

describe("job polling", () => {
  test("polls until a terminal state, then stops", () => {
    expect(jobRefetchInterval(undefined)).toBe(800);
    expect(jobRefetchInterval({ state: "queued" })).toBe(800);
    expect(jobRefetchInterval({ state: "running" })).toBe(800);
    for (const s of ["succeeded", "failed", "cancelled"]) {
      expect(isTerminal({ state: s })).toBe(true);
      expect(jobRefetchInterval({ state: s })).toBe(false);
    }
  });
});
