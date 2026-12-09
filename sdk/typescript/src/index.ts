/**
 * ContractLens TypeScript SDK: logical versions, typed errors and proof states over the
 * REST API. Works in Node >= 20 and browsers (fetch). Never embed an admin token in a
 * browser bundle: use a per-user token from your identity provider.
 */

export type Status = "PROVED" | "COUNTEREXAMPLE" | "UNKNOWN" | "NOT_APPLICABLE" | "INVALID_DOMAIN";
export type Verdict = "verified" | "rejected" | "inconclusive";
export type JobState = "queued" | "running" | "succeeded" | "failed" | "cancelled";
export type ErrorCode =
  | "INVALID_INPUT" | "UNAUTHENTICATED" | "NOT_FOUND" | "POLICY_DENIED"
  | "CONFLICT" | "APPROVAL_REQUIRED" | "RESOURCE_LIMIT" | "INTERNAL_ERROR";

export interface Obligation {
  id: string;
  status: Status;
  reason?: string | null;
  empirical?: { status: "TESTED_PASS" | "TESTED_FAIL"; samples: number; seed: number } | null;
  witness?: { validated: boolean; inputs: unknown[]; observed: unknown; explanation: string } | null;
}

export interface Report {
  results: Obligation[];
  assumptions: string[];
  /**
   * Narrowings of the legal domain by the proof profile that PROVED results rely on. When
   * present the verdict is "inconclusive": the proofs hold only within that subset.
   */
  narrowedScope?: string[];
}

export interface Job {
  id: string;
  projectId: string;
  kind: "verification" | "compile";
  state: JobState;
  result: null | { verdict?: Verdict; summary?: Record<string, number>; report?: Report; artifacts?: Artifact[] };
  error: null | { code: string; message: string };
}

export interface Artifact { path: string; target: "wasm" | "python" | "typescript" | "other"; sha256: string; size: number }
export interface Page<T> { items: T[]; nextCursor: string | null }

export class ContractLensError extends Error {
  constructor(
    readonly status: number,
    readonly code: ErrorCode,
    readonly detail: string,
    readonly requestId?: string,
    readonly errors: unknown[] = [],
  ) {
    super(`${code}: ${detail}`);
    this.name = "ContractLensError";
  }
}

export interface ClientOptions {
  baseUrl?: string;
  token?: string;
  fetch?: typeof fetch;
}

function uuid(): string {
  return globalThis.crypto.randomUUID();
}

export class Client {
  readonly baseUrl: string;
  private readonly token?: string;
  private readonly f: typeof fetch;

  constructor(opts: ClientOptions = {}) {
    this.baseUrl = (opts.baseUrl ?? "http://127.0.0.1:8080").replace(/\/$/, "");
    this.token = opts.token;
    this.f = opts.fetch ?? globalThis.fetch.bind(globalThis);
  }

  async request<T>(method: string, path: string, body?: unknown, idempotencyKey?: string): Promise<T> {
    const r = await this.raw(method, path, body, idempotencyKey);
    return (await r.json()) as T;
  }

  async raw(method: string, path: string, body?: unknown, idempotencyKey?: string): Promise<Response> {
    const headers: Record<string, string> = {};
    if (this.token) headers.authorization = `Bearer ${this.token}`;
    if (idempotencyKey) headers["idempotency-key"] = idempotencyKey;
    if (body !== undefined) headers["content-type"] = "application/json";
    const r = await this.f(this.baseUrl + path, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
    if (r.status >= 400) {
      let p: Record<string, unknown> = {};
      try { p = (await r.json()) as Record<string, unknown>; } catch { p = { code: "INTERNAL_ERROR", detail: r.statusText }; }
      throw new ContractLensError(r.status, (p.code as ErrorCode) ?? "INTERNAL_ERROR", String(p.detail ?? ""), p.requestId as string | undefined, (p.errors as unknown[]) ?? []);
    }
    return r;
  }

  async *paginate<T>(path: string, limit = 100): AsyncGenerator<T> {
    let cursor: string | null = null;
    do {
      const sep = path.includes("?") ? "&" : "?";
      const page: Page<T> = await this.request("GET", `${path}${sep}limit=${limit}${cursor ? `&cursor=${cursor}` : ""}`);
      yield* page.items;
      cursor = page.nextCursor;
    } while (cursor);
  }

  capabilities() { return this.request<Record<string, unknown>>("GET", "/v1/capabilities"); }
  createProject(name: string, idempotencyKey?: string) { return this.request<{ id: string; name: string }>("POST", "/v1/projects", { name }, idempotencyKey); }
  addSchema(projectId: string, name: string, text: string, format?: string) {
    return this.request<{ schema: { id: string }; revision: { id: string; digest: string } }>("POST", `/v1/projects/${projectId}/schemas`, { name, text, format });
  }
  addSchemaRevision(schemaId: string, text: string, format?: string) { return this.request<{ id: string }>("POST", `/v1/schemas/${schemaId}/revisions`, { text, format }); }
  addMapping(projectId: string, text: string, name?: string) {
    return this.request<{ mapping: { id: string }; revision: { id: string; ok: boolean; diagnostics: unknown[] } }>("POST", `/v1/projects/${projectId}/mappings`, { text, name });
  }
  addMappingRevision(mappingId: string, text: string) { return this.request<{ id: string; ok: boolean }>("POST", `/v1/mappings/${mappingId}/revisions`, { text }); }
  validateMapping(mappingId: string, text: string) { return this.request<{ ok: boolean; diagnostics: unknown[] }>("POST", `/v1/mappings/${mappingId}/validate`, { text }); }
  approve(mappingId: string, revisionId: string, note?: string) { return this.request<{ id: string; irDigest: string }>("POST", `/v1/mappings/${mappingId}/approve`, { revisionId, note }); }
  revoke(versionId: string, reason: string) { return this.request<{ id: string; revokedAt: number }>("POST", `/v1/mapping-versions/${versionId}/revoke`, { reason }); }
  async auditExport(projectId: string): Promise<Record<string, unknown>[]> {
    const r = await this.raw("GET", `/v1/projects/${projectId}/audit/export`);
    return (await r.text()).split("\n").filter(Boolean).map((l) => JSON.parse(l) as Record<string, unknown>);
  }
  obligations(versionId: string) { return this.request<{ obligations: string[]; assumptions: string[] }>("GET", `/v1/mapping-versions/${versionId}/obligations`); }
  verify(versionId: string, opts: { samples?: number; idempotencyKey?: string } = {}) {
    return this.request<Job>("POST", `/v1/mapping-versions/${versionId}/verification-jobs`, opts.samples === undefined ? {} : { samples: opts.samples }, opts.idempotencyKey ?? uuid());
  }
  compile(versionId: string, targets: Artifact["target"][] = ["wasm", "python", "typescript"], idempotencyKey?: string) {
    return this.request<Job>("POST", `/v1/mapping-versions/${versionId}/compile`, { targets }, idempotencyKey ?? uuid());
  }
  job(jobId: string) { return this.request<Job>("GET", `/v1/verification-jobs/${jobId}`); }
  cancel(jobId: string) { return this.request<Job>("POST", `/v1/verification-jobs/${jobId}/cancel`); }
  witnesses(jobId: string) { return this.request<{ items: { obligation: string; source: "solver" | "empirical"; witness: unknown }[] }>("GET", `/v1/verification-jobs/${jobId}/witnesses`); }
  async artifacts(jobId: string) { return (await this.request<{ artifacts: Artifact[] }>("GET", `/v1/compilation-jobs/${jobId}/artifacts`)).artifacts; }
  async downloadArtifact(jobId: string, index: number) { return new Uint8Array(await (await this.raw("GET", `/v1/compilation-jobs/${jobId}/artifacts/${index}`)).arrayBuffer()); }
  bundle(versionId: string) { return this.request<{ id: string; sha256: string; signed: boolean }>("POST", `/v1/mapping-versions/${versionId}/bundle`); }
  verifyBundle(bundleId: string, replay = false) { return this.request<{ valid: boolean }>("POST", `/v1/bundles/${bundleId}/verify`, { replay }); }

  /** Poll until the job is terminal (exponential backoff up to 5 s). */
  async wait(jobId: string, timeoutMs = 600_000): Promise<Job> {
    const deadline = Date.now() + timeoutMs;
    let delay = 200;
    for (;;) {
      const j = await this.job(jobId);
      if (j.state === "succeeded" || j.state === "failed" || j.state === "cancelled") return j;
      if (Date.now() > deadline) throw new Error(`job ${jobId} is still ${j.state}`);
      await new Promise((r) => setTimeout(r, delay));
      delay = Math.min(delay * 1.5, 5000);
    }
  }
}

/** Every applicable obligation PROVED. UNKNOWN never counts as a pass. */
export function isVerified(job: Job): boolean {
  return job.state === "succeeded" && job.result?.verdict === "verified";
}

/** Narrowed proof scope of a verification job (empty when the proofs cover the whole domain). */
export function narrowedScope(job: Job): string[] {
  return job.result?.report?.narrowedScope ?? [];
}

export function counterexamples(job: Job): Obligation[] {
  return (job.result?.report?.results ?? []).filter((o) => o.status === "COUNTEREXAMPLE");
}
