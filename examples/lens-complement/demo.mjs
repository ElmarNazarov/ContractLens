// Demo D (Node.js): the same lens with an AES-256-GCM encrypted file complement store.
// Run after `contractlens compile mappings/order-view.yaml --target typescript --out out`:
//
//     node demo.mjs out/ts
//
// The generated module never writes the store: lensGetPlan / lensPutPlan return a plan that the
// caller applies with compare-and-set (applyPlan). EncryptedFileStore is an EXAMPLE: key
// handling, retention and access control are the caller's policy (spec 8.4).
import { createCipheriv, createDecipheriv, createHmac, randomBytes } from "node:crypto";
import { mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, unlinkSync, writeFileSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import assert from "node:assert/strict";

const pkg = resolve(process.argv[2] ?? "out/ts");
const m = await import(pathToFileURL(join(pkg, "index.mjs")));

class EncryptedFileStore {
  constructor(dir, key) {
    this.dir = dir;
    this.key = key;
  }
  path(key) {
    return join(this.dir, createHmac("sha256", this.key).update(key).digest("hex") + ".bin");
  }
  get(key) {
    const p = this.path(key);
    if (!existsSync(p)) return null;
    const b = readFileSync(p);
    const d = createDecipheriv("aes-256-gcm", this.key, b.subarray(0, 12));
    d.setAuthTag(b.subarray(b.length - 16));
    const doc = JSON.parse(Buffer.concat([d.update(b.subarray(12, b.length - 16)), d.final()]).toString("utf8"));
    return { snapshot: doc.snapshot, version: doc.version };
  }
  // Single-process example: Node runs this synchronously, so check-and-write is atomic here.
  compareAndSet(key, expectedVersion, plan) {
    const cur = this.get(key);
    if ((cur ? cur.version : null) !== (expectedVersion ?? null)) return false;
    const p = this.path(key);
    if (plan.delete) {
      if (existsSync(p)) unlinkSync(p);
      return true;
    }
    const iv = randomBytes(12);
    const c = createCipheriv("aes-256-gcm", this.key, iv);
    const body = Buffer.concat([c.update(JSON.stringify({ snapshot: plan.snapshot, version: plan.newVersion })), c.final()]);
    writeFileSync(p + ".tmp", Buffer.concat([iv, body, c.getAuthTag()]));
    renameSync(p + ".tmp", p);
    return true;
  }
}

function code(f) {
  try {
    f();
    return "none";
  } catch (e) {
    return e.code ?? String(e);
  }
}

function run(store, label) {
  const order = { id: "O-1", status: "open", warehouse: "W7", internal_note: "fragile" };
  const t0 = 1_700_000_000;
  let { view, plan } = m.lensGetPlan(store, order, t0);
  assert.deepEqual(view, { id: "O-1", status: "open" });
  m.applyPlan(store, plan);
  let r = m.lensPutPlan(store, { id: "O-1", status: "shipped" }, "O-1", t0 + 60);
  assert.deepEqual(r.source, { ...order, status: "shipped" });
  assert.equal(r.plan.expectedVersion, 1);
  m.applyPlan(store, r.plan);
  const a = m.lensPutPlan(store, { id: "O-1", status: "cancelled" }, "O-1", t0 + 120);
  const b = m.lensPutPlan(store, { id: "O-1", status: "open" }, "O-1", t0 + 121);
  m.applyPlan(store, a.plan);
  assert.equal(code(() => m.applyPlan(store, b.plan)), "E_COMPLEMENT_CONFLICT");
  const b2 = m.lensPutPlan(store, { id: "O-1", status: "open" }, "O-1", t0 + 122);
  m.applyPlan(store, b2.plan);
  assert.equal(store.get(m.complementKey("O-1")).version, 4);
  assert.equal(code(() => m.applyPlan(store, b2.plan)), "E_COMPLEMENT_CONFLICT");
  assert.equal(code(() => m.lensPut({ id: "O-1", status: "open" }, a.plan.snapshot, 4, t0 + 130)), "E_COMPLEMENT_STALE");
  try {
    m.lensPutPlan(store, { id: "O-1", status: "open" }, "O-1", t0 + 122 + 86_401);
    assert.fail("expired complement accepted");
  } catch (e) {
    assert.ok(e instanceof m.ComplementExpired, String(e));
    assert.ok(e.plan.delete);
    m.applyPlan(store, e.plan);
  }
  assert.equal(code(() => m.lensPutPlan(store, { id: "O-1", status: "open" }, "O-1", t0 + 200_000)), "E_COMPLEMENT_MISSING");
  console.log(`demo D (${label}): get/put, two-writer CAS, replay and TTL ok`);
}

run(new m.InMemoryComplementStore(), "in-memory store");
const dir = mkdtempSync(join(tmpdir(), "cl-demo-d-"));
try {
  run(new EncryptedFileStore(dir, randomBytes(32)), "AES-256-GCM file store");
  for (const f of readdirSync(dir)) {
    const raw = readFileSync(join(dir, f));
    assert.ok(!raw.includes("W7") && !raw.includes("fragile"));
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
console.log(`proof status of the package: ${m.PROOF_STATUS} (IR ${m.IR_DIGEST})`);
