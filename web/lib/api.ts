"use client";

export class ApiError extends Error {
  constructor(readonly status: number, readonly code: string, readonly detail: string, readonly errors: Diagnostic[] = []) {
    super(`${code}: ${detail}`);
  }
}

export interface Diagnostic { code: string; message: string; path?: string; severity?: string; span?: { line: number; col: number } }

export function token(): string | null {
  return typeof window === "undefined" ? null : sessionStorage.getItem("cl.token");
}

export async function api<T = any>(method: string, path: string, body?: unknown): Promise<T> {
  const headers: Record<string, string> = {};
  const tok = token();
  if (tok) headers.authorization = `Bearer ${tok}`;
  if (body !== undefined) headers["content-type"] = "application/json";
  const r = await fetch(`/api${path}`, { method, headers, body: body === undefined ? undefined : JSON.stringify(body), cache: "no-store" });
  if (r.status >= 400) {
    let p: any = {};
    try { p = await r.json(); } catch { p = { code: "INTERNAL_ERROR", detail: r.statusText }; }
    throw new ApiError(r.status, p.code ?? "INTERNAL_ERROR", p.detail ?? "", p.errors ?? []);
  }
  return r.json() as Promise<T>;
}

export async function download(path: string, name: string) {
  const headers: Record<string, string> = {};
  const tok = token();
  if (tok) headers.authorization = `Bearer ${tok}`;
  const r = await fetch(`/api${path}`, { headers, cache: "no-store" });
  if (!r.ok) {
    let p: any = {};
    try { p = await r.json(); } catch { p = { code: "INTERNAL_ERROR", detail: r.statusText }; }
    throw new ApiError(r.status, p.code ?? "INTERNAL_ERROR", p.detail ?? r.statusText, p.errors ?? []);
  }
  const url = URL.createObjectURL(await r.blob());
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.click();
  URL.revokeObjectURL(url);
}
