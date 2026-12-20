// Compile & adapter output (spec §3 "safe preview/checksum, run synthetic test"; §9 POST
// /mapping-versions/{id}/test "synthetic fixtures/profile only"). Previews are plain text
// rendered by React into <pre>: never evaluated, never inserted as HTML.

export const TARGETS = ["wasm", "python", "typescript"] as const;
/** Bytes shown in a preview; longer artifacts are cut and marked as truncated. */
export const PREVIEW_CAP = 256 * 1024;
/** Artifacts above this size are not fetched for a preview at all. */
export const PREVIEW_MAX_FETCH = 4 * 1024 * 1024;
/** Server bound of POST /mapping-versions/{id}/test samples. */
export const MAX_TEST_SAMPLES = 2000;

const TEXT_EXT = /\.(?:m?js|cjs|ts|py|pyi|json|toml|txt|md|cfg|ini|ya?ml)$/i;

type Json = Record<string, any>;

/** Whether an artifact is source text that may be previewed (wasm only shows digest and size). */
export function previewable(a: Json): boolean {
  const path = String(a?.path ?? "");
  if (a?.target === "wasm" || /\.wasm$/i.test(path)) return false;
  if (typeof a?.size === "number" && a.size > PREVIEW_MAX_FETCH) return false;
  return TEXT_EXT.test(path);
}

/** UTF-8 text of an artifact for a preview, or null when it is not text. */
export function decodePreview(bytes: Uint8Array, cap = PREVIEW_CAP): { text: string; truncated: boolean } | null {
  const truncated = bytes.length > cap;
  let cut = truncated ? cap : bytes.length;
  // Do not split a UTF-8 sequence at the cut: back up to a lead byte.
  if (truncated) while (cut > 0 && (bytes[cut] & 0xc0) === 0x80) cut--;
  const slice = bytes.subarray(0, cut);
  if (slice.includes(0)) return null;
  try {
    return { text: new TextDecoder("utf-8", { fatal: true }).decode(slice), truncated };
  } catch {
    return null;
  }
}

export interface TestView {
  passed: number;
  failed: string[];
  cases: number;
  mismatches: unknown[];
  backend: string;
  ok: boolean;
}

/** The engine TestReport (crates/cli/src/engine.rs) of a synthetic test run. */
export function testView(r: Json): TestView {
  const failed: string[] = Array.isArray(r?.fixturesFailed) ? r.fixturesFailed.map(String) : [];
  const mismatches: unknown[] = Array.isArray(r?.differentialMismatches) ? r.differentialMismatches : [];
  return {
    passed: Number(r?.fixturesPassed ?? 0),
    failed,
    cases: Number(r?.differentialCases ?? 0),
    mismatches,
    backend: String(r?.backend ?? ""),
    ok: failed.length === 0 && mismatches.length === 0,
  };
}

/** Fixtures typed by the user: a JSON array of {name, input, expect?, expectError?}. */
export function checkFixtures(v: unknown): { ok: true; fixtures: Json[] } | { ok: false; key: string; vars?: Record<string, string> } {
  if (!Array.isArray(v)) return { ok: false, key: "test.fixturesNotArray" };
  for (let i = 0; i < v.length; i++) {
    const f = v[i];
    if (!f || typeof f !== "object" || Array.isArray(f) || typeof f.name !== "string" || !("input" in f)) {
      return { ok: false, key: "test.fixtureShape", vars: { n: String(i + 1) } };
    }
    const extra = Object.keys(f).filter((k) => !["name", "input", "expect", "expectError"].includes(k));
    if (extra.length) return { ok: false, key: "test.fixtureField", vars: { n: String(i + 1), field: extra[0] } };
  }
  return { ok: true, fixtures: v as Json[] };
}

/** The verification job a compile job was gated on, if any. */
export const gatingJob = (job: Json): string | null => job?.result?.verificationJobId ?? job?.input?.verificationJobId ?? null;
