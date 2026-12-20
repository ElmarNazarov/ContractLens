// Start script of the web image: point the /api proxy at CONTRACTLENS_API_URL, then start the server.
// Next.js evaluates `rewrites` at build time, so without this the image would always call the
// build-time default (http://127.0.0.1:8080) instead of the API of the deployment.
import { readFileSync, writeFileSync } from "node:fs";

const api = new URL(process.env.CONTRACTLENS_API_URL ?? "http://127.0.0.1:8080");
if (api.protocol !== "http:" && api.protocol !== "https:") throw new Error("CONTRACTLENS_API_URL must be an http(s) URL");
const manifest = JSON.parse(readFileSync(new URL("./routes-manifest.template.json", import.meta.url), "utf8"));
const proxy = manifest.rewrites.afterFiles.filter((r) => r.source === "/api/:path*");
if (proxy.length !== 1) throw new Error("routes-manifest.json has no single /api proxy rule");
proxy[0].destination = `${api.href.replace(/\/+$/, "")}/:path*`;
writeFileSync("/tmp/contractlens-routes-manifest.json", JSON.stringify(manifest));
await import("./server.js");
