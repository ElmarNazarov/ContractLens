// Run: node --test bench/perf/fairness.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { isFair } from "./fairness.mjs";

const job = (project, createdAt, startedAt) => ({ project, createdAt, startedAt });
// 14 jobs created at 0 that start at 10, 20, ... 140.
const burst = Array.from({ length: 14 }, (_, i) => job(0, 0, 10 + i * 10));

test("a first-in-first-out queue makes the late projects wait for the burst", () => {
  assert.equal(isFair([...burst, job(1, 1, 150), job(2, 1, 160)]), false);
});

test("one starved job is enough", () => {
  assert.equal(isFair([...burst, job(1, 1, 15), job(2, 1, 160)]), false);
});

test("late projects served during the burst are fair", () => {
  assert.equal(isFair([...burst, job(1, 1, 15), job(2, 1, 35)]), true);
});

test("jobs that arrived after the burst drained were not held back by it", () => {
  assert.equal(isFair([...burst, job(1, 145, 150), job(2, 145, 151)]), true);
});
