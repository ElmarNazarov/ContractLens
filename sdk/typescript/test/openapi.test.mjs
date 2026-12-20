// SD-04 / §17.2: the SDK is validated against schemas/openapi.json. Every request the client can
// send is a documented operation, ErrorCode equals Problem.code, and the status, verdict, job
// state and job kind unions equal the document's enums.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { Client, ERROR_CODES, STATUSES, EMPIRICAL_STATUSES, VERDICTS, JOB_STATES, JOB_KINDS } from "../dist/index.js";

const spec = JSON.parse(readFileSync(new URL("../../../schemas/openapi.json", import.meta.url), "utf8"));
const S = spec.components.schemas;
const same = (a, b) => assert.deepEqual([...a].sort(), [...b].sort());

function documented(method, path) {
  return Object.entries(spec.paths).some(([tpl, ops]) =>
    new RegExp(`^${tpl.replace(/\{[^/]+\}/g, "[^/]+")}$`).test(path) && method.toLowerCase() in ops);
}

test("every client call is a documented operation", async () => {
  const calls = [];
  const fetch = async (url, init) => {
    calls.push([init.method, new URL(url).pathname]);
    const doc = { id: "job_1", kind: "verification", state: "succeeded", items: [], nextCursor: null, artifacts: [], latestRevisionId: "srv_1" };
    return new Response(JSON.stringify(doc), { status: 200, headers: { "content-type": "application/json" } });
  };
  const c = new Client({ baseUrl: "http://sdk.test", fetch });
  const skip = new Set(["constructor", "request", "raw", "paginate"]);
  const names = Object.getOwnPropertyNames(Client.prototype).filter((n) => !skip.has(n));
  assert.ok(names.length > 30, names.join());
  const silent = [];
  for (const n of names) {
    const before = calls.length;
    const args = Array.from({ length: c[n].length }, (_, i) => `arg${i}_00000000000000000000`);
    const r = c[n](...args);
    if (r && typeof r[Symbol.asyncIterator] === "function") { for await (const _ of r); } else await r;
    if (calls.length === before) silent.push(n);
  }
  assert.deepEqual(silent, [], "methods that send no request");
  const undocumented = calls.filter(([m, p]) => !documented(m, p));
  assert.deepEqual(undocumented, [], "SDK calls not in schemas/openapi.json");
});

test("error codes and enums match the document", () => {
  same(ERROR_CODES, S.Problem.properties.code.enum);
  same(JOB_KINDS, S.Job.properties.kind.enum);
  same(JOB_STATES, S.Job.properties.state.enum);
  const ob = S.JobObligations.properties;
  same(VERDICTS, ob.verdict.enum.filter((v) => v !== null));
  same(STATUSES, ob.obligations.items.properties.status.enum);
  same(EMPIRICAL_STATUSES, ob.obligations.items.properties.empirical.properties.status.enum);
  for (const k of ["stale", "staleReason", "gate"]) {
    assert.ok(S.JobView.allOf[1].required.includes(k), k);
    assert.ok(S.JobSummary.required.includes(k), k);
    assert.ok(ob[k], k);
  }
});
