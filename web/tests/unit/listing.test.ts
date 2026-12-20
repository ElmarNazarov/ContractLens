import { expect, test } from "vitest";
import { allItems, latest, revocation } from "../../lib/listing";

test("allItems follows nextCursor to the end of an oldest-first listing", async () => {
  const pages: Record<string, { items: number[]; nextCursor: string | null }> = {
    "": { items: [1, 2], nextCursor: "a" }, a: { items: [3, 4], nextCursor: "b" }, b: { items: [5], nextCursor: null },
  };
  const seen: string[] = [];
  const items = await allItems(async (c) => { seen.push(c ?? ""); return pages[c ?? ""]; });
  expect(items).toEqual([1, 2, 3, 4, 5]);
  expect(seen).toEqual(["", "a", "b"]);
});

test("latest shows the newest jobs first", () => {
  const jobs = Array.from({ length: 60 }, (_, i) => ({ id: `job_${i}` }));
  expect(latest(jobs, 3).map((j) => j.id)).toEqual(["job_59", "job_58", "job_57"]);
  expect(latest([], 3)).toEqual([]);
});

test("revocation is read from revokedAt, revokedBy and revokeReason", () => {
  expect(revocation({ approvedBy: "alice" } as never)).toBeNull();
  expect(revocation({ revokedAt: null })).toBeNull();
  expect(revocation({ revokedAt: 5, revokedBy: "bob", revokeReason: "wrong rounding" })).toEqual({ by: "bob", reason: "wrong rounding" });
});
