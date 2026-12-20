// HTTP client for the same-origin /api proxy (next.config.mjs). Responses are parsed with
// the lossless JSON parser so exact numbers reach the screen unchanged, and request bodies
// are written with it so an exact number typed or copied by the user is sent unchanged.
import { parse, stringify } from "./json";

export interface Diagnostic { code: string; message: string; path?: string; severity?: string; span?: { line: number; col: number } }

export class ApiError extends Error {
  constructor(readonly status: number, readonly code: string, readonly detail: string, readonly errors: Diagnostic[] = []) {
    super(`${code}: ${detail}`);
  }
}

export function token(): string | null {
  return typeof window === "undefined" ? null : sessionStorage.getItem("cl.token");
}

function headers(json: boolean): Record<string, string> {
  const h: Record<string, string> = {};
  const tok = token();
  if (tok) h.authorization = `Bearer ${tok}`;
  if (json) h["content-type"] = "application/json";
  return h;
}

async function problem(r: Response): Promise<ApiError> {
  let p: Record<string, any> = {};
  try {
    p = parse(await r.text()) as Record<string, any>;
  } catch {
    p = { code: "INTERNAL_ERROR", detail: r.statusText };
  }
  return new ApiError(r.status, p.code ?? "INTERNAL_ERROR", p.detail ?? r.statusText, Array.isArray(p.errors) ? p.errors : []);
}

export async function api<T = any>(method: string, path: string, body?: unknown): Promise<T> {
  const r = await fetch(`/api${path}`, { method, headers: headers(body !== undefined), body: body === undefined ? undefined : stringify(body), cache: "no-store" });
  if (r.status >= 400) throw await problem(r);
  const text = await r.text();
  return (text ? parse(text) : null) as T;
}

/** Raw bytes of an authenticated download (artifact previews). */
export async function fetchBytes(path: string): Promise<Uint8Array> {
  const r = await fetch(`/api${path}`, { headers: headers(false), cache: "no-store" });
  if (!r.ok) throw await problem(r);
  return new Uint8Array(await r.arrayBuffer());
}

export async function download(path: string, name: string) {
  const r = await fetch(`/api${path}`, { headers: headers(false), cache: "no-store" });
  if (!r.ok) throw await problem(r);
  const url = URL.createObjectURL(await r.blob());
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.click();
  // Revoking at once can cancel the download in some browsers.
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
}
