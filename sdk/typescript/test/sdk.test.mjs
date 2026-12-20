import { test } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Client, ContractLensError, isVerified, isStale, counterexamples, narrowedScope, logicalVersions } from "../dist/index.js";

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

const ENTRY = '{"title":"Entry","type":"object","required":["key","st"],"properties":{"key":{"type":"string","maxLength":20},"st":{"type":"string","enum":["open","done"]}}}';
const HOP2 = `apiVersion: contractlens.io/v1
name: invoice-entry
source: acc#Invoice
target: led#Entry
mode: preserve_selected
preserve: [ref, state]
mapping:
  key: {op: field, path: ref}
  st: {op: field, path: state}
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
  const zip = await c.downloadBundle(b.id);
  assert.deepEqual([...zip.slice(0, 2)], [0x50, 0x4b]);
  assert.equal((await c.verifyBundle(b.id, { trustedKeys: [] })).valid, true);
});

test("sdk operation set: inspect, test, versions, compose, cancel, drift makes results stale", async (t) => {
  const exe = process.env.CONTRACTLENS_SERVER_BIN;
  if (!exe) return t.skip("CONTRACTLENS_SERVER_BIN not set");
  const port = 20000 + Math.floor(Math.random() * 20000);
  const srv = spawn(exe, ["--bind", `127.0.0.1:${port}`, "--data", mkdtempSync(join(tmpdir(), "cl-ts-"))], { stdio: "ignore" });
  t.after(() => srv.kill());
  const c = new Client({ baseUrl: `http://127.0.0.1:${port}` });
  for (let i = 0; i < 100; i++) { try { await c.capabilities(); break; } catch { await new Promise((r) => setTimeout(r, 100)); } }
  const p = await c.createProject("ops");
  const erp = await c.addSchema(p.id, "erp", ORDER, "jsonschema");
  await c.addSchema(p.id, "acc", INVOICE, "jsonschema");
  await c.addSchema(p.id, "led", ENTRY, "jsonschema");
  const rev = await c.inspectSchema(erp.schema.id);
  assert.ok(rev.digest.startsWith("sha256:") && "Order" in rev.ir.entities);
  const wider = ORDER.replace('"void"]', '"void","refunded"]');
  assert.equal((await c.validateSchema(erp.schema.id, wider, "jsonschema")).valid, true);
  const m = await c.addMapping(p.id, base("status"));
  assert.equal((await c.suggest(m.mapping.id, "erp#Order", "acc#Invoice")).reviewRequired, true);
  const v1 = await c.approve(m.mapping.id, m.revision.id);
  const j1 = await c.wait((await c.verify(v1.id, { samples: 100 })).id);
  const ws = (await c.witnesses(j1.id)).items;
  assert.ok(ws.length > 0 && ws.every((w) => w.source !== "solver" || w.witness.validated));
  const tr = await c.test(v1.id, [{ name: "paid", input: { id: "A1", status: "paid" }, expect: { ref: "A1", state: "done" } }], 50);
  assert.equal(tr.fixturesPassed, 1);
  const r2 = await c.addMappingRevision(m.mapping.id, base("{path: status, equiv: [[paid, void]]}") + "lossPolicy: {reviewer: finance}\n");
  const v2 = await c.approve(m.mapping.id, r2.id);
  const j2 = await c.wait((await c.verify(v2.id)).id);
  assert.ok(isVerified(j2) && j2.stale === false && j2.gate.eligible, JSON.stringify(j2.gate));
  const lv = logicalVersions(j2);
  assert.deepEqual([lv.versionIds, lv.irDigests], [[v2.id], [v2.irDigest]]);
  assert.ok(lv.semantics && lv.compiler && lv.solver);
  const scope = await c.proofScope(j2.id);
  assert.deepEqual([scope.stale, scope.versionIds], [false, [v2.id]]);
  const vs = []; for await (const x of c.versions(m.mapping.id)) vs.push(x.id);
  assert.deepEqual(vs.sort(), [v1.id, v2.id].sort());
  assert.equal((await c.version(v2.id)).irDigest, v2.irDigest);
  const h = await c.addMapping(p.id, HOP2);
  const hv = await c.approve(h.mapping.id, h.revision.id);
  assert.ok(isVerified(await c.wait((await c.verify(hv.id)).id)));
  const comp = await c.compose(p.id, "order-entry", [v2.id, hv.id]);
  const cj = await c.wait(comp.job.id);
  assert.equal(cj.state, "succeeded");
  assert.deepEqual((await c.composition(comp.composition.id)).stages, [v2.id, hv.id]);
  const extra = await c.verify(v2.id);
  assert.equal((await c.cancel(extra.id)).id, extra.id);
  assert.ok(["cancelled", "succeeded"].includes((await c.wait(extra.id)).state));
  const nr = await c.addSchemaRevision(erp.schema.id, wider, "jsonschema");
  const d = await c.drift(p.id, erp.revision.id, nr.id);
  assert.ok(d.affectedMappingVersions.some((a) => a.mappingVersionId === v2.id), JSON.stringify(d.affectedMappingVersions));
  assert.equal((await c.driftResults(d.id)).id, d.id);
  const stale = await c.job(j2.id);
  assert.equal(stale.result.verdict, "verified", "the verdict is never rewritten");
  assert.ok(isStale(stale) && !isVerified(stale) && /drift/.test(stale.staleReason));
  assert.equal(stale.gate.eligible, false);
  const sums = []; for await (const s of c.versionJobs(v2.id)) sums.push(s);
  assert.ok(sums.some((s) => s.id === j2.id && s.stale === true));
  await assert.rejects(c.compile(v2.id), (e) => e.code === "APPROVAL_REQUIRED");
});

test("a stale result is never verified", () => {
  const job = (extra) => ({ id: "job_1", projectId: "p", kind: "verification", state: "succeeded", error: null,
    result: { verdict: "verified", report: { results: [], assumptions: [] } }, ...extra });
  assert.equal(isVerified(job({ stale: false })), true);
  assert.equal(isVerified(job({ stale: true, staleReason: "solver changed" })), false);
  assert.equal(isVerified(job({ staleAt: 5 })), false, "older servers only stamp staleAt");
  assert.equal(isVerified(job({ staleAt: null })), true);
});

test("narrowedScope lists the narrowings an inconclusive proof relies on", () => {
  const job = (scope) => ({ id: "job_1", projectId: "p", kind: "verification", state: "succeeded", error: null,
    result: { verdict: "inconclusive", report: { results: [], assumptions: [], ...(scope ? { narrowedScope: scope } : {}) } } });
  assert.deepEqual(narrowedScope(job(["items: at most 8 items"])), ["items: at most 8 items"]);
  assert.equal(isVerified(job(["items: at most 8 items"])), false);
  assert.deepEqual(narrowedScope(job()), []);
  assert.deepEqual(narrowedScope({ ...job(), result: null }), []);
});
