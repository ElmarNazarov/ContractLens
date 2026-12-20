// English/Russian catalogue checks (CL-NFR-19). Every key the UI can ask for must exist in
// both languages, including keys built from server enums in template strings: those enums
// are read from schemas/openapi.json and from the server and verifier sources, so a new
// status, job state or problem code fails this test until it is translated.
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, test } from "vitest";
import messages from "../../lib/messages.json";
import { KINDS, PROFILE_FIELDS } from "../../lib/obligations";

const root = join(__dirname, "..", "..");
const repo = join(root, "..");
const en = messages.en as Record<string, string>;
const ru = messages.ru as Record<string, string>;

function sources(): Array<[string, string]> {
  const out: Array<[string, string]> = [];
  const walk = (d: string) => {
    for (const f of readdirSync(d)) {
      const p = join(d, f);
      if (statSync(p).isDirectory()) walk(p);
      else if (/\.tsx?$/.test(p)) out.push([p, readFileSync(p, "utf8")]);
    }
  };
  walk(join(root, "app"));
  walk(join(root, "lib"));
  return out;
}

const openapi = JSON.parse(readFileSync(join(repo, "schemas", "openapi.json"), "utf8"));
const api = readFileSync(join(repo, "crates", "server", "src", "api.rs"), "utf8");
const verifier = readFileSync(join(repo, "crates", "verify", "src", "obligations.rs"), "utf8");
const schemaRs = readFileSync(join(repo, "crates", "core", "src", "schema.rs"), "utf8");

/** A string array literal of the capabilities document in crates/server/src/api.rs. */
function capability(name: string): string[] {
  const m = new RegExp(`"${name}":\\s*\\[([^\\]]*)\\]`).exec(api);
  if (!m) throw new Error(`capability ${name} not found in api.rs`);
  return [...m[1].matchAll(/"([^"]+)"/g)].map((x) => x[1]);
}

/** Variant names of `pub enum Ty` in snake_case. */
function tyKinds(): string[] {
  const body = /pub enum Ty \{([\s\S]*?)\n\}/.exec(schemaRs)![1];
  return [...body.matchAll(/^\s{4}([A-Z][A-Za-z]*)\b/gm)].map((m) => m[1].replace(/[A-Z]/g, (c, i) => (i ? "_" : "") + c.toLowerCase()));
}

/** Values every template prefix `t(\`prefix.${...}\`)` may receive. */
const ENUMS: Record<string, string[]> = {
  error: openapi.components.schemas.Problem.properties.code.enum,
  jobState: [...openapi.components.schemas.Job.properties.state.enum, "unknown"],
  status: [...capability("statuses"), "PROVED_SCOPED"],
  empirical: capability("empiricalStatuses"),
  target: capability("compileTargets"),
  verdict: ["verified", "rejected", "inconclusive", "stale", "notGateEligible", "unknown"],
  severity: ["error", "warning", "info"],
  profile: Object.keys(openapi.components.schemas.Profile.properties),
  kind: KINDS,
  kindHelp: KINDS,
  ty: [...tyKinds(), "other"],
  policy: Object.keys(openapi.components.schemas.RetentionPolicy.properties),
  quota: Object.keys(openapi.components.schemas.QuotaReq.properties),
};
/** Prefixes whose keys are optional: the UI checks `hasKey` and falls back to the code. */
const OPTIONAL = new Set(["diag"]);

describe("catalogues", () => {
  test("en and ru have the same keys and no empty value", () => {
    expect(Object.keys(ru).sort()).toEqual(Object.keys(en).sort());
    for (const [k, v] of Object.entries(ru)) expect(v.trim().length, k).toBeGreaterThan(0);
  });

  test("en and ru use the same placeholders", () => {
    const ph = (s: string) => [...s.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();
    for (const k of Object.keys(en)) expect(ph(ru[k]), k).toEqual(ph(en[k]));
  });
});

describe("keys used by the UI", () => {
  const files = sources();

  test("every literal t(\"key\") exists", () => {
    for (const [f, src] of files) {
      for (const m of src.matchAll(/\bt\("([a-zA-Z0-9_.]+)"/g)) expect(en, `${f}: ${m[1]}`).toHaveProperty([m[1]]);
    }
  });

  test("every key named in a string literal exists", () => {
    const prefixes = "chip|ty|lab|stale|gate|verdict|jobState|status|test|verify|repair|adapter|schema|severity|profile|kind|empirical|target|plan|job|mapping|error|common|nav|project|projects|settings|app|policy|approvals|annotations|members|audit|quota";
    const re = new RegExp(`["'\`]((?:${prefixes})\\.[A-Za-z0-9_.]*[A-Za-z0-9_])["'\`]`, "g");
    for (const [f, src] of files) {
      for (const m of src.matchAll(re)) expect(en, `${f}: ${m[1]}`).toHaveProperty([m[1]]);
    }
  });

  test("every template prefix has a known enum, and every enum value is translated", () => {
    const used = new Set<string>();
    for (const [, src] of files) for (const m of src.matchAll(/[`]([a-zA-Z]+)\.\$\{/g)) used.add(m[1]);
    for (const p of used) {
      if (OPTIONAL.has(p)) continue;
      expect(ENUMS, `template prefix ${p}. has no enum source in this test`).toHaveProperty([p]);
      for (const v of ENUMS[p]) {
        expect(en, `${p}.${v}`).toHaveProperty([`${p}.${v}`]);
        expect(ru, `${p}.${v}`).toHaveProperty([`${p}.${v}`]);
      }
    }
    expect(used.has("error") && used.has("status") && used.has("verdict") && used.has("jobState")).toBe(true);
  });

  test("the enum sources are real: problem codes, statuses and theorem kinds", () => {
    expect(ENUMS.error).toContain("UNSUPPORTED");
    expect(ENUMS.error).toContain("INCONCLUSIVE");
    expect(ENUMS.status).toContain("UNKNOWN");
    expect(PROFILE_FIELDS.every((f) => ENUMS.profile.includes(f))).toBe(true);
    // Every theorem kind the verifier names has a title.
    const body = /fn kind\(&self\) -> &'static str \{([\s\S]*?)\n {4}\}/.exec(verifier)![1];
    const kinds = [...body.matchAll(/=> "([a-z_]+)"/g)].map((m) => m[1]);
    expect(kinds.length).toBeGreaterThan(5);
    for (const k of kinds) expect(KINDS).toContain(k);
  });
});
