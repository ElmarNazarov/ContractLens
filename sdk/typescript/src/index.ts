/**
 * ContractLens TypeScript SDK: logical versions, typed errors and proof states over the
 * REST API. Works in Node >= 20 and browsers (fetch). Never embed an admin token in a
 * browser bundle: use a per-user token from your identity provider.
 *
 * The runtime enums, error codes and request paths are checked against
 * `schemas/openapi.json` by `test/openapi.test.mjs`.
 */

export const STATUSES = ["PROVED", "COUNTEREXAMPLE", "UNKNOWN", "NOT_APPLICABLE", "INVALID_DOMAIN"] as const;
export const EMPIRICAL_STATUSES = ["TESTED_PASS", "TESTED_FAIL"] as const;
export const VERDICTS = ["verified", "rejected", "inconclusive"] as const;
export const JOB_STATES = ["queued", "running", "succeeded", "failed", "cancelled"] as const;
export const JOB_KINDS = ["verification", "compile", "drift", "bundle_replay"] as const;
/** One per Problem.code of the OpenAPI document. */
export const ERROR_CODES = [
  "INVALID_INPUT", "UNAUTHENTICATED", "NOT_FOUND", "POLICY_DENIED", "CONFLICT",
  "APPROVAL_REQUIRED", "RESOURCE_LIMIT", "UNSUPPORTED", "INCONCLUSIVE", "INTERNAL_ERROR",
] as const;

export type Status = (typeof STATUSES)[number];
export type EmpiricalStatus = (typeof EMPIRICAL_STATUSES)[number];
export type Verdict = (typeof VERDICTS)[number];
export type JobState = (typeof JOB_STATES)[number];
export type JobKind = (typeof JOB_KINDS)[number];
export type ErrorCode = (typeof ERROR_CODES)[number];

export interface Witness { validated: boolean; inputs: unknown[]; observed: unknown; explanation: string }

export interface Obligation {
  id: string;
  kind?: string;
  status: Status;
  reason?: string | null;
  /** Empirical evidence for an UNKNOWN obligation; never a proof. */
  empirical?: { status: EmpiricalStatus; samples: number; seed: number; witness?: Witness | null } | null;
  witness?: Witness | null;
  /** Proof scope: narrowings made by the proof profile. */
  narrowed?: string[];
  /** Over-approximated constraints (sound for PROVED; witnesses are re-validated). */
  overApproximated?: string[];
  elapsedMs?: number;
}

export interface SolverInfo { name: string; version: string; mode: string }

export interface Report {
  kind?: string;
  /** Verifier semantics, compiler and IR digests the result is bound to (§10). */
  semantics?: string;
  compiler?: string;
  irDigests?: string[];
  solver?: SolverInfo | null;
  profile?: Record<string, number>;
  results: Obligation[];
  assumptions: string[];
  /**
   * Narrowings of the legal domain by the proof profile that PROVED results rely on. When
   * present the verdict is "inconclusive": the proofs hold only within that subset.
   */
  narrowedScope?: string[];
  verdict?: Verdict;
}

/** Whether a job may gate compilation and bundle export, and why not. */
export interface Gate { eligible: boolean; reason: string | null }

export interface Job {
  id: string;
  projectId: string;
  kind: JobKind;
  state: JobState;
  input?: { versionIds?: string[]; versionId?: string; [k: string]: unknown };
  result: null | { verdict?: Verdict; summary?: Record<string, number>; report?: Report; artifacts?: Artifact[] };
  error: null | { code: string; message: string };
  attempts?: number;
  cancelRequested?: boolean;
  createdAt?: number;
  /** Set when a drift check invalidated this result. */
  staleAt?: number | null;
  /** Read-only, computed by the server on every read; the verdict is never rewritten. */
  stale?: boolean;
  staleReason?: string | null;
  gate?: Gate;
}

export interface JobSummary { id: string; kind: JobKind; state: JobState; verdict: Verdict | null; createdAt?: number; stale: boolean; staleReason: string | null; gate: Gate }

/** GET /verification-jobs/{id}/obligations: the exact scope a result is bound to. */
export interface ProofScope {
  jobId: string;
  kind: JobKind;
  state: JobState;
  verdict: Verdict | null;
  summary: Record<string, number> | null;
  assumptions: string[] | null;
  solver: SolverInfo | null;
  profile: Record<string, number> | null;
  semantics: string | null;
  compiler: string | null;
  irDigests: string[];
  versionIds: string[];
  narrowedScope: string[];
  obligations: Obligation[] | null;
  stale: boolean;
  staleReason: string | null;
  gate: Gate;
}

export interface Artifact { path: string; target: "wasm" | "python" | "typescript" | "other"; sha256: string; size: number }
export interface Page<T> { items: T[]; nextCursor: string | null }
export interface SchemaRevision { id: string; schemaId: string; projectId: string; format: string; digest: string; revision?: number; ir: { entities: Record<string, unknown> }; diagnostics: unknown[]; unsupported: unknown[] }
export interface MappingVersion { id: string; projectId: string; mappingId: string; revisionId: string; irDigest: string; approvedBy: string; revokedAt?: number | null }
export interface DriftCheck {
  id: string; projectId: string; fromRevisionId: string; toRevisionId: string;
  diff: { changes: unknown[] };
  affectedMappingVersions: { mappingVersionId: string; status: "breaking" | "reverify"; staleProof?: boolean; staleJobs?: string[] }[];
}
export interface Composition { id: string; projectId: string; name: string; stages: string[]; warnings: string[]; verificationJobId: string }
/** POST /mappings/{id}/suggestions: an untrusted draft that always needs review. */
export interface Suggestion {
  suggestionId?: string;
  origin?: "deterministic" | "model";
  candidates?: { target: string; expr: unknown; origin: string; evidence: { kind: string; ref: string }[]; confidence?: number }[];
  questions?: unknown[];
  draft: string;
  typeCheck?: { ok: boolean; diagnostics: unknown[] };
  reviewRequired: true;
}
export interface TestReport { fixturesPassed: number; fixturesFailed: string[]; differentialCases: number; differentialMismatches: unknown[]; backend: string }
export interface Fixture { name: string; input: unknown; expect?: unknown; expectError?: string }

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
  toolchains() { return this.request<Record<string, unknown>>("GET", "/v1/toolchains"); }
  createProject(name: string, idempotencyKey?: string) { return this.request<{ id: string; name: string }>("POST", "/v1/projects", { name }, idempotencyKey); }
  projects() { return this.paginate<{ id: string; name: string }>("/v1/projects"); }
  project(projectId: string) { return this.request<{ id: string; name: string }>("GET", `/v1/projects/${projectId}`); }

  // schemas (inspect)
  addSchema(projectId: string, name: string, text: string, format?: string) {
    return this.request<{ schema: { id: string }; revision: { id: string; digest: string } }>("POST", `/v1/projects/${projectId}/schemas`, { name, text, format });
  }
  addSchemaRevision(schemaId: string, text: string, format?: string) { return this.request<SchemaRevision>("POST", `/v1/schemas/${schemaId}/revisions`, { text, format }); }
  schemas(projectId: string) { return this.paginate<{ id: string; name: string; latestRevisionId: string }>(`/v1/projects/${projectId}/schemas`); }
  schema(schemaId: string) { return this.request<{ id: string; name: string; latestRevisionId: string }>("GET", `/v1/schemas/${schemaId}`); }
  schemaRevisions(schemaId: string) { return this.paginate<SchemaRevision>(`/v1/schemas/${schemaId}/revisions`); }
  schemaRevision(revisionId: string) { return this.request<SchemaRevision>("GET", `/v1/schema-revisions/${revisionId}`); }
  schemaDiagnostics(revisionId: string) { return this.request<Record<string, unknown>>("GET", `/v1/schema-revisions/${revisionId}/diagnostics`); }
  /** The schema's latest revision: canonical IR, digest, diagnostics and unsupported constructs. */
  async inspectSchema(schemaId: string) { return this.schemaRevision((await this.schema(schemaId)).latestRevisionId); }
  /** Dry-run import of candidate text as a revision of this schema (nothing is stored). */
  validateSchema(schemaId: string, text: string, format?: string) {
    return this.request<{ valid: boolean; digest?: string; diagnostics: unknown[]; unsupported?: unknown[] }>("POST", `/v1/schemas/${schemaId}/validate`, { text, format });
  }

  // mappings
  addMapping(projectId: string, text: string, name?: string) {
    return this.request<{ mapping: { id: string }; revision: { id: string; ok: boolean; diagnostics: unknown[] } }>("POST", `/v1/projects/${projectId}/mappings`, { text, name });
  }
  addMappingRevision(mappingId: string, text: string) { return this.request<{ id: string; ok: boolean }>("POST", `/v1/mappings/${mappingId}/revisions`, { text }); }
  validateMapping(mappingId: string, text: string) { return this.request<{ ok: boolean; diagnostics: unknown[] }>("POST", `/v1/mappings/${mappingId}/validate`, { text }); }
  /** Draft a mapping (deterministic unless useModel and the project consented); never an approval. */
  suggest(mappingId: string, source: string, target: string, opts: { useModel?: boolean } = {}) {
    return this.request<Suggestion>("POST", `/v1/mappings/${mappingId}/suggestions`, { source, target, useModel: opts.useModel ?? false });
  }
  approve(mappingId: string, revisionId: string, note?: string) { return this.request<MappingVersion>("POST", `/v1/mappings/${mappingId}/approve`, { revisionId, note }); }
  /** Immutable mapping versions (logical versions) of a mapping. */
  versions(mappingId: string) { return this.paginate<MappingVersion>(`/v1/mappings/${mappingId}/versions`); }
  version(versionId: string) { return this.request<MappingVersion>("GET", `/v1/mapping-versions/${versionId}`); }
  /** Job summaries of a mapping version, with stale, staleReason and gate. */
  versionJobs(versionId: string) { return this.paginate<JobSummary>(`/v1/mapping-versions/${versionId}/jobs`); }
  revoke(versionId: string, reason: string) { return this.request<MappingVersion>("POST", `/v1/mapping-versions/${versionId}/revoke`, { reason }); }
  async auditExport(projectId: string): Promise<Record<string, unknown>[]> {
    const r = await this.raw("GET", `/v1/projects/${projectId}/audit/export`);
    return (await r.text()).split("\n").filter(Boolean).map((l) => JSON.parse(l) as Record<string, unknown>);
  }

  // plan, verify, compile, test
  /** Plan: the obligations a verification of this version will check (no solving). */
  obligations(versionId: string) { return this.request<{ obligations: string[]; assumptions: string[]; irDigest: string }>("GET", `/v1/mapping-versions/${versionId}/obligations`); }
  verify(versionId: string, opts: { samples?: number; profile?: Record<string, number>; idempotencyKey?: string } = {}) {
    const body: Record<string, unknown> = {};
    if (opts.samples !== undefined) body.samples = opts.samples;
    if (opts.profile !== undefined) body.profile = opts.profile;
    return this.request<Job>("POST", `/v1/mapping-versions/${versionId}/verification-jobs`, body, opts.idempotencyKey ?? uuid());
  }
  compile(versionId: string, targets: Artifact["target"][] = ["wasm", "python", "typescript"], idempotencyKey?: string) {
    return this.request<Job>("POST", `/v1/mapping-versions/${versionId}/compile`, { targets }, idempotencyKey ?? uuid());
  }
  test(versionId: string, fixtures: Fixture[], samples = 300) {
    return this.request<TestReport>("POST", `/v1/mapping-versions/${versionId}/test`, { fixtures, samples });
  }

  // jobs
  job(jobId: string) { return this.request<Job>("GET", `/v1/verification-jobs/${jobId}`); }
  /** Per-obligation statuses and what the result is bound to (semantics, compiler, solver, IR, versions, staleness). */
  proofScope(jobId: string) { return this.request<ProofScope>("GET", `/v1/verification-jobs/${jobId}/obligations`); }
  cancel(jobId: string) { return this.request<Job>("POST", `/v1/verification-jobs/${jobId}/cancel`); }
  witnesses(jobId: string) { return this.request<{ items: { obligation: string; source: "solver" | "empirical"; witness: Witness }[] }>("GET", `/v1/verification-jobs/${jobId}/witnesses`); }
  async artifacts(jobId: string) { return (await this.request<{ artifacts: Artifact[] }>("GET", `/v1/compilation-jobs/${jobId}/artifacts`)).artifacts; }
  async downloadArtifact(jobId: string, index: number) { return new Uint8Array(await (await this.raw("GET", `/v1/compilation-jobs/${jobId}/artifacts/${index}`)).arrayBuffer()); }

  // compose, drift, bundles
  /** Verify an ordered chain of mapping versions; returns the composition and its job. */
  compose(projectId: string, name: string, stages: string[], idempotencyKey?: string) {
    return this.request<{ composition: Composition; job: Job }>("POST", `/v1/projects/${projectId}/compositions`, { name, stages }, idempotencyKey ?? uuid());
  }
  composition(compositionId: string) { return this.request<Composition>("GET", `/v1/compositions/${compositionId}`); }
  /** Semantic diff of two schema revisions; affected mapping versions' proofs become stale. */
  drift(projectId: string, fromRevisionId: string, toRevisionId: string) {
    return this.request<DriftCheck>("POST", `/v1/projects/${projectId}/drift-checks`, { fromRevisionId, toRevisionId });
  }
  driftResults(driftCheckId: string) { return this.request<DriftCheck>("GET", `/v1/drift-checks/${driftCheckId}/results`); }
  bundle(versionId: string) { return this.request<{ id: string; sha256: string; signed: boolean; size: number }>("POST", `/v1/mapping-versions/${versionId}/bundle`); }
  async downloadBundle(bundleId: string) { return new Uint8Array(await (await this.raw("GET", `/v1/bundles/${bundleId}/download`)).arrayBuffer()); }
  verifyBundle(bundleId: string, opts: boolean | { replay?: boolean; trustedKeys?: string[] } = {}) {
    const o = typeof opts === "boolean" ? { replay: opts } : opts;
    return this.request<{ valid: boolean }>("POST", `/v1/bundles/${bundleId}/verify`, { replay: o.replay ?? false, trustedKeys: o.trustedKeys ?? [] });
  }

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

/** True when the result no longer stands: drift, or another semantics, compiler or solver. */
export function isStale(job: Job): boolean {
  return job.stale ?? (job.staleAt !== undefined && job.staleAt !== null);
}

/**
 * Every applicable obligation PROVED and the result still current. UNKNOWN never counts as a
 * pass, and neither does a result that drift or a toolchain change invalidated.
 */
export function isVerified(job: Job): boolean {
  return job.state === "succeeded" && job.result?.verdict === "verified" && !isStale(job);
}

/** Narrowed proof scope of a verification job (empty when the proofs cover the whole domain). */
export function narrowedScope(job: Job): string[] {
  return job.result?.report?.narrowedScope ?? [];
}

export function counterexamples(job: Job): Obligation[] {
  return (job.result?.report?.results ?? []).filter((o) => o.status === "COUNTEREXAMPLE");
}

/** The mapping versions, IR digests, semantics, compiler and solver a result is bound to. */
export function logicalVersions(job: Job) {
  const r = job.result?.report;
  return {
    versionIds: job.input?.versionIds ?? (job.input?.versionId ? [job.input.versionId] : []),
    irDigests: r?.irDigests ?? [],
    semantics: r?.semantics ?? null,
    compiler: r?.compiler ?? null,
    solver: r?.solver ?? null,
  };
}
