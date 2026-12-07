import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { allItems, latest, revocation } from "../lib/listing.ts";

test("allItems follows nextCursor to the end of an oldest-first listing", async () => {
  const pages = { "": { items: [1, 2], nextCursor: "a" }, a: { items: [3, 4], nextCursor: "b" }, b: { items: [5], nextCursor: null } };
  const seen = [];
  const items = await allItems(async (c) => { seen.push(c ?? ""); return pages[c ?? ""]; });
  assert.deepEqual(items, [1, 2, 3, 4, 5]);
  assert.deepEqual(seen, ["", "a", "b"]);
});

test("latest shows the newest jobs first", () => {
  const jobs = Array.from({ length: 60 }, (_, i) => ({ id: `job_${i}` }));
  assert.deepEqual(latest(jobs, 3).map((j) => j.id), ["job_59", "job_58", "job_57"]);
  assert.deepEqual(latest([], 3), []);
});

test("revocation is read from revokedAt, revokedBy and revokeReason", () => {
  assert.equal(revocation({ approvedBy: "alice" }), null);
  assert.equal(revocation({ approvedBy: "alice", revokedAt: null }), null);
  assert.deepEqual(revocation({ revokedAt: 5, revokedBy: "bob", revokeReason: "wrong rounding" }), { by: "bob", reason: "wrong rounding" });
});

test("mapping page: revoked versions, authenticated bundle download, newest jobs", () => {
  const src = readFileSync(new URL("../app/mappings/[id]/page.tsx", import.meta.url), "utf8");
  // A navigation cannot carry the bearer token; the bundle must go through download().
  assert.doesNotMatch(src, /window\.location/);
  assert.match(src, /download\(`\/v1\/bundles\/\$\{b\.id\}\/download`/);
  assert.match(src, /revocation\(v\)/);
  assert.match(src, /allItems(<[^>]*>)?\(/);
  assert.doesNotMatch(src, /jobs\?limit=50`\)\)\.items/);
});

test("job page shows the narrowed proof scope of an inconclusive report", () => {
  const src = readFileSync(new URL("../app/jobs/[id]/page.tsx", import.meta.url), "utf8");
  const messages = JSON.parse(readFileSync(new URL("../lib/messages.json", import.meta.url)));
  assert.match(src, /report\?\.narrowedScope/);
  assert.match(src, /t\("job\.narrowedScope"\)/);
  for (const lang of ["en", "ru"]) assert.ok(messages[lang]["job.narrowedScope"], lang);
});
