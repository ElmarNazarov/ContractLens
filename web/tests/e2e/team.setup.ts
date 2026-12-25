// Starts what the team tests need: a contractlens-server in team mode with tokens made up for
// this run, and a UI origin for it. The API target of the built UI is compiled into its routes
// (the personal-mode server), so the origin is a small proxy: /api goes to the team server, all
// other requests to the UI under test. Needs CONTRACTLENS_SERVER_BIN; without it nothing is
// started and the team tests fail with that hint.
import { spawn } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { closeSync, mkdirSync, mkdtempSync, openSync, rmSync, writeFileSync } from "node:fs";
import { createServer, request, type IncomingMessage, type ServerResponse } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { FullConfig } from "@playwright/test";
import { PRINCIPALS, TEAM_API_PORT, TEAM_WEB_PORT, TOKENS_ENV } from "./team.env";

const HOST = "127.0.0.1";
const START_TIMEOUT_MS = 60_000;

function forward(target: URL, path: string, req: IncomingMessage, res: ServerResponse): void {
  const up = request({ hostname: target.hostname, port: target.port, path, method: req.method, headers: { ...req.headers, host: target.host } }, (r) => {
    res.writeHead(r.statusCode ?? 502, r.headers);
    r.pipe(res);
  });
  up.on("error", (e) => (res.headersSent ? res.destroy(e) : res.writeHead(502).end(String(e))));
  res.on("close", () => up.destroy());
  req.pipe(up);
}

export default async function setup(config: FullConfig): Promise<(() => Promise<void>) | undefined> {
  const bin = process.env.CONTRACTLENS_SERVER_BIN;
  if (!bin) return undefined;
  const ui = new URL(config.projects.find((p) => p.name.startsWith("screens"))?.use.baseURL ?? `http://${HOST}:3000`);
  const api = new URL(`http://${HOST}:${TEAM_API_PORT}`);

  const dir = mkdtempSync(join(tmpdir(), "contractlens-team-"));
  const tokens = Object.fromEntries(PRINCIPALS.map((p) => [p, randomBytes(32).toString("hex")]));
  // The server gets hashes only, as in a real deployment.
  const tokensFile = join(dir, "tokens");
  writeFileSync(tokensFile, PRINCIPALS.map((p) => `${p}:${createHash("sha256").update(tokens[p]).digest("hex")}\n`).join(""), { mode: 0o600 });

  const logDir = config.projects[0].outputDir;
  mkdirSync(logDir, { recursive: true });
  const log = openSync(join(logDir, "team-server.log"), "w");
  const server = spawn(bin, ["--bind", api.host, "--data", join(dir, "data")], {
    env: { ...process.env, CONTRACTLENS_MODE: "team", CONTRACTLENS_TOKENS_FILE: tokensFile },
    stdio: ["ignore", log, log],
  });
  closeSync(log);
  let failed: string | null = null;
  const exited = new Promise<void>((done) => {
    server.once("exit", (code) => { failed ??= `exited with ${code}`; done(); });
    server.once("error", (e) => { failed ??= String(e); done(); });
  });
  const proxy = createServer((req, res) => {
    const path = req.url ?? "/";
    if (path.startsWith("/api/")) forward(api, path.slice(4), req, res);
    else forward(ui, path, req, res);
  });
  const stop = async () => {
    proxy.closeAllConnections();
    await new Promise((done) => proxy.close(done));
    server.kill();
    await exited;
    rmSync(dir, { recursive: true, force: true });
  };

  try {
    const deadline = Date.now() + START_TIMEOUT_MS;
    const healthy = () => fetch(new URL("/health", api)).then((r) => r.ok, () => false);
    while (!(await healthy())) {
      if (failed || Date.now() > deadline) throw new Error(`team server on ${api.host}: ${failed ?? "no answer"}; see ${join(logDir, "team-server.log")}`);
      await new Promise((r) => setTimeout(r, 100));
    }
    // A server that was there before answers too, but it does not know these tokens.
    const known = await fetch(new URL("/v1/projects", api), { headers: { authorization: `Bearer ${tokens[PRINCIPALS[0]]}` } });
    if (!known.ok) throw new Error(`another server already listens on ${api.host}; set CL_TEAM_API_PORT`);
    await new Promise<void>((done, fail) => proxy.once("error", fail).listen(TEAM_WEB_PORT, HOST, done));
  } catch (e) {
    await stop();
    throw e;
  }
  process.env[TOKENS_ENV] = JSON.stringify(tokens); // read by the test workers
  return stop;
}
