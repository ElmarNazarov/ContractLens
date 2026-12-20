// Throughput of the generated TypeScript package on the 1 KiB records (CL-NFR-11).
//
// Usage: node wrapper_bench.mjs PACKAGE_DIR RECORDS.jsonl OUT.json [--smoke]
//
// One caller, one `forward` call per record (the package runs each call in its worker thread).
// Writes the milliseconds of every call and the records per second of every batch;
// `contractlens-perf report` does the statistics.
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

const [packageDir, recordsFile, outFile, flag] = process.argv.slice(2);
const [warmup, batches, size] = flag === "--smoke" ? [5, 3, 10] : [500, 50, 200];
const records = readFileSync(recordsFile, "utf8").split("\n").map((line) => JSON.parse(line));
const { forward } = await import(pathToFileURL(resolve(packageDir, "index.mjs")));

for (let i = 0; i < warmup; i++) forward(records[i % records.length]);
const callMs = [];
const recordsPerSecond = [];
for (let b = 0; b < batches; b++) {
  const start = performance.now();
  let last = start;
  for (let i = 0; i < size; i++) {
    forward(records[(b * size + i) % records.length]);
    const now = performance.now();
    callMs.push(now - last);
    last = now;
  }
  recordsPerSecond.push((size * 1000) / (last - start));
}
writeFileSync(outFile, JSON.stringify({ threads: 1, batchRecords: size, recordsPerSecond, callMs }));
