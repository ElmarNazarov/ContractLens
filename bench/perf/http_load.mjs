// API latency under load (CL-NFR-15): 50 clients read metadata without pausing while 20 small
// verification jobs run. Node, because one event loop adds less client-side delay than 50 threads.
//
// Usage: node http_load.mjs OUT.json [--smoke]
//   PERF_SERVER_BIN    contractlens-server to start on a free loopback port, or
//   PERF_API_URL       a running deployment, with PERF_API_TOKEN as its bearer token
//   PERF_DATABASE_URL  PostgreSQL URL for the started server (default: file store)
//
// Every round submits 20 jobs, a burst of 14 in one project and then 3 each in two others, and
// lasts until all of them finished, so every latency sample was taken while jobs were submitted,
// queued or running. `contractlens-perf report` does the statistics.
import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import https from "node:https";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { isFair } from "./fairness.mjs";

const [outFile, flag] = process.argv.slice(2);
const smoke = flag === "--smoke";
const CLIENTS = 50;
const JOBS_PER_PROJECT = [14, 3, 3];
const ROUNDS = smoke ? 1 : 10;
const WARMUP_MS = smoke ? 200 : 5000;
const ROUND_TIMEOUT_MS = 300_000;
const { PERF_SERVER_BIN, PERF_API_URL, PERF_API_TOKEN, PERF_DATABASE_URL } = process.env;

const ORDER = {
  title: "Order", type: "object", required: ["id", "status"],
  properties: { id: { type: "string", maxLength: 20 }, status: { type: "string", enum: ["new", "paid", "void"] } },
};
const INVOICE = {
  title: "Invoice", type: "object", required: ["ref", "state"],
  properties: { ref: { type: "string", maxLength: 20 }, state: { type: "string", enum: ["open", "done"] } },
};
const MAPPING = {
  apiVersion: "contractlens.io/v1", name: "order-invoice", source: "erp#Order", target: "acc#Invoice",
  mode: "preserve_selected", preserve: ["id", "status"],
  mapping: {
    ref: { op: "field", path: "id" },
    state: { op: "map_enum", value: { op: "field", path: "status" }, cases: { new: "open", paid: "done", void: "done" } },
  },
};
const TERMINAL = new Set(["succeeded", "failed", "cancelled"]);
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

let base;
let transport;
let agent;

function connect(url) {
  base = new URL(url);
  transport = base.protocol === "https:" ? https : http;
  agent = new transport.Agent({ keepAlive: true });
}

function request(method, path, body) {
  return new Promise((done, fail) => {
    const data = body === undefined ? undefined : JSON.stringify(body);
    const headers = { accept: "application/json" };
    if (PERF_API_URL && PERF_API_TOKEN) headers.authorization = `Bearer ${PERF_API_TOKEN}`;
    if (data !== undefined) headers["content-type"] = "application/json";
    if (method === "POST") headers["idempotency-key"] = randomUUID();
    const req = transport.request(new URL(path, base), { method, headers, agent, timeout: 30_000 }, (res) => {
      const chunks = [];
      res.on("data", (c) => chunks.push(c));
      res.on("end", () => done({ status: res.statusCode, text: Buffer.concat(chunks).toString() }));
      res.on("error", fail);
    });
    req.on("timeout", () => req.destroy(new Error("timeout")));
    req.on("error", fail);
    req.end(data);
  });
}

async function call(method, path, body) {
  const r = await request(method, path, body);
  if (r.status < 200 || r.status > 299) throw new Error(`${method} ${path}: HTTP ${r.status} ${r.text.slice(0, 300)}`);
  return JSON.parse(r.text);
}

function freePort() {
  return new Promise((done, fail) => {
    const s = createServer();
    s.on("error", fail);
    s.listen(0, "127.0.0.1", () => {
      const { port } = s.address();
      s.close(() => done(port));
    });
  });
}

// Starts the server in personal mode (loopback only) on a fresh data directory; returns a
// function that stops it and removes the directory.
async function startServer() {
  const data = mkdtempSync(join(tmpdir(), "cl-perf-"));
  const port = await freePort();
  const env = { ...process.env, CONTRACTLENS_LOG: "warn" };
  if (PERF_DATABASE_URL) env.CONTRACTLENS_DATABASE_URL = PERF_DATABASE_URL;
  const child = spawn(PERF_SERVER_BIN, ["--bind", `127.0.0.1:${port}`, "--data", data], { env, stdio: ["ignore", 2, 2] });
  let gone = null;
  const exited = new Promise((done) => {
    child.on("exit", (code, signal) => done((gone = `server exited (${signal ?? code})`)));
    child.on("error", (e) => done((gone = `server did not start: ${e.message}`)));
  });
  const stop = async () => {
    child.kill("SIGTERM");
    const force = setTimeout(() => child.kill("SIGKILL"), 10_000);
    await exited;
    clearTimeout(force);
    rmSync(data, { recursive: true, force: true });
  };
  connect(`http://127.0.0.1:${port}`);
  for (const end = Date.now() + 30_000; gone === null && Date.now() < end; await sleep(50)) {
    const r = await request("GET", "/ready").catch(() => null);
    if (r?.status === 200) return stop;
  }
  const why = gone ?? "server did not become ready";
  await stop();
  throw new Error(why);
}

async function seedProject(i) {
  const { id: project } = await call("POST", "/v1/projects", { name: `perf-${i}`, allowSelfApproval: true });
  for (const [name, schema] of [["erp", ORDER], ["acc", INVOICE]]) {
    await call("POST", `/v1/projects/${project}/schemas`, { name, text: JSON.stringify(schema), format: "jsonschema" });
  }
  const m = await call("POST", `/v1/projects/${project}/mappings`, { text: JSON.stringify(MAPPING) });
  const version = await call("POST", `/v1/mappings/${m.mapping.id}/approve`, { revisionId: m.revision.id });
  return { project, mapping: m.mapping.id, version: version.id };
}

async function round(projects) {
  const submit = (project) =>
    Promise.all(
      Array.from({ length: JOBS_PER_PROJECT[project] }, async () => ({
        project,
        r: await request("POST", `/v1/mapping-versions/${projects[project].version}/verification-jobs`, {}),
      })),
    );
  // The burst is in the queue before the other projects arrive.
  const responses = await submit(0);
  responses.push(...(await Promise.all([submit(1), submit(2)])).flat());
  let open = responses.filter(({ r }) => r.status === 202).map(({ project, r }) => ({ project, ...JSON.parse(r.text) }));
  const admitted = open.length;
  const finished = [];
  for (const end = Date.now() + ROUND_TIMEOUT_MS; open.length > 0 && Date.now() < end; ) {
    await sleep(100);
    const now = await Promise.all(
      open.map(async ({ project, id }) => ({ project, ...(await call("GET", `/v1/verification-jobs/${id}`)) })),
    );
    finished.push(...now.filter((j) => TERMINAL.has(j.state)));
    open = now.filter((j) => !TERMINAL.has(j.state));
  }
  return {
    submitted: responses.length,
    admitted,
    succeeded: finished.filter((j) => j.state === "succeeded").length,
    fair: finished.length === responses.length && isFair(finished),
    queueWaitMs: JOBS_PER_PROJECT.map((_, p) => finished.filter((j) => j.project === p).map((j) => j.startedAt - j.createdAt)),
  };
}

async function measure() {
  const projects = [];
  for (const i of JOBS_PER_PROJECT.keys()) projects.push(await seedProject(i));
  const endpoints = projects.flatMap((p) => [
    ["projects", "/v1/projects"],
    ["project", `/v1/projects/${p.project}`],
    ["project-schemas", `/v1/projects/${p.project}/schemas`],
    ["mapping", `/v1/mappings/${p.mapping}`],
    ["mapping-version", `/v1/mapping-versions/${p.version}`],
    ["project-jobs", `/v1/projects/${p.project}/jobs`],
  ]);
  const latenciesMs = Object.fromEntries(endpoints.map(([name]) => [name, []]));
  let errors = 0;
  let recording = false;
  let running = true;
  const client = async (offset) => {
    for (let i = offset; running; i++) {
      const [name, path] = endpoints[i % endpoints.length];
      // A request that outlives its round still counts: dropping it would hide slow ones.
      const counts = recording;
      const start = performance.now();
      const r = await request("GET", path).catch((e) => ({ status: e.message }));
      const ms = performance.now() - start;
      if (!counts) continue;
      if (r.status === 200) latenciesMs[name].push(Math.round(ms * 1000) / 1000);
      else if (errors++ < 5) console.error(`GET ${path}: ${r.status}`);
    }
  };
  const clients = Array.from({ length: CLIENTS }, (_, i) => client(i));
  const rounds = [];
  try {
    await sleep(WARMUP_MS);
    for (let i = 0; i < ROUNDS; i++) {
      recording = true;
      rounds.push(await round(projects));
      recording = false;
    }
  } finally {
    running = false;
    await Promise.all(clients);
  }
  return {
    clients: CLIENTS,
    errors,
    backend: PERF_API_URL ? "unknown" : PERF_DATABASE_URL ? "postgres" : "file store",
    deployment: PERF_API_URL ? "external" : "one local server on the same machine as the clients",
    rounds,
    latenciesMs,
  };
}

let stop = async () => {};
if (PERF_API_URL) connect(PERF_API_URL);
else if (PERF_SERVER_BIN) stop = await startServer();
else throw new Error("set PERF_SERVER_BIN or PERF_API_URL");
try {
  writeFileSync(outFile, JSON.stringify(await measure()));
} finally {
  agent.destroy();
  await stop();
}
