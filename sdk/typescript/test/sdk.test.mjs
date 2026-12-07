import { test } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Client, ContractLensError, isVerified, counterexamples, narrowedScope } from "../dist/index.js";

const ORDER = '{"title":"Order","type":"object","required":["id","status"],"properties":{"id":{"type":"string","maxLength":20},"status":{"type":"string","enum":["new","paid","void"]}}}';
const INVOICE = '{"title":"Invoice","type":"object","required":["ref","state"],"properties":{"ref":{"type":"string","maxLength":20},"state":{"type":"string","enum":["open","done"]}}}';
const base = (p) => `apiVersion: contractlens.io/v1
name: order-invoice
source: erp#Order
target: acc#Invoice
mode: preserve_selected
preserve: [id, ${p}]
mapping:
  ref: {op: field, path: id}
  state: {op: map_enum, value: {op: field, path: status}, cases: {new: open, paid: done, void: done}}
`;

test("sdk lifecycle against a real server", async (t) => {
  const exe = process.env.CONTRACTLENS_SERVER_BIN;
  if (!exe) return t.skip("CONTRACTLENS_SERVER_BIN not set");
  const port = 20000 + Math.floor(Math.random() * 20000);
  const srv = spawn(exe, ["--bind", `127.0.0.1:${port}`, "--data", mkdtempSync(join(tmpdir(), "cl-ts-"))], { stdio: "ignore" });
  t.after(() => srv.kill());
  const c = new Client({ baseUrl: `http://127.0.0.1:${port}` });
  for (let i = 0; i < 100; i++) { try { await c.capabilities(); break; } catch { await new Promise((r) => setTimeout(r, 100)); } }

  const p = await c.createProject("ts", "key-1");
  assert.equal((await c.createProject("ts", "key-1")).id, p.id);
  await assert.rejects(c.createProject("other", "key-1"), (e) => e instanceof ContractLensError && e.code === "CONFLICT");
  await c.addSchema(p.id, "erp", ORDER, "jsonschema");
  await c.addSchema(p.id, "acc", INVOICE, "jsonschema");
  const m = await c.addMapping(p.id, base("status"));
  const v = await c.approve(m.mapping.id, m.revision.id);
  assert.ok((await c.obligations(v.id)).obligations.includes("collision:status"));
  const j = await c.wait((await c.verify(v.id, { samples: 100 })).id);
  assert.equal(isVerified(j), false);
  assert.deepEqual(counterexamples(j).map((o) => o.id), ["collision:status"]);
  await assert.rejects(c.compile(v.id), (e) => e.code === "APPROVAL_REQUIRED" && e.status === 409);

  const r2 = await c.addMappingRevision(m.mapping.id, base("{path: status, equiv: [[paid, void]]}") + "lossPolicy: {reviewer: finance}\n");
  const v2 = await c.approve(m.mapping.id, r2.id);
  assert.ok(isVerified(await c.wait((await c.verify(v2.id)).id)));
  const cj = await c.wait((await c.compile(v2.id, ["wasm"])).id);
  assert.equal(cj.state, "succeeded");
  const arts = await c.artifacts(cj.id);
  const wasm = await c.downloadArtifact(cj.id, arts.findIndex((a) => a.path === "wasm/mapping.wasm"));
  assert.deepEqual([...wasm.slice(0, 4)], [0, 97, 115, 109]);
  const b = await c.bundle(v2.id);
  assert.equal((await c.verifyBundle(b.id, true)).valid, true);
  let n = 0;
  for await (const _ of c.paginate(`/v1/projects/${p.id}/audit`, 2)) n++;
  assert.ok(n >= 3);
});

test("narrowedScope lists the narrowings an inconclusive proof relies on", () => {
  const job = (scope) => ({ id: "job_1", projectId: "p", kind: "verification", state: "succeeded", error: null,
    result: { verdict: "inconclusive", report: { results: [], assumptions: [], ...(scope ? { narrowedScope: scope } : {}) } } });
  assert.deepEqual(narrowedScope(job(["items: at most 8 items"])), ["items: at most 8 items"]);
  assert.equal(isVerified(job(["items: at most 8 items"])), false);
  assert.deepEqual(narrowedScope(job()), []);
  assert.deepEqual(narrowedScope({ ...job(), result: null }), []);
});
