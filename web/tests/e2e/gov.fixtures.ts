// Recorded responses of a team project for the governance screens, shaped like those of
// crates/server: project, policy, approval requests, annotation sets, members, service
// principals, quota and audit. `as` picks whose rights the server applies.
import type { Page } from "@playwright/test";

const page1 = (items: unknown[], nextCursor: string | null = null) => ({ items, nextCursor });
const T0 = 1_790_000_000_000;
export const DIGEST = `sha256:${"4".repeat(64)}`;

const spec = (extra: object) => ({
  apiVersion: "contractlens.io/v1", name: "order-view", source: "erp#Order", target: "portal#OrderView", mode: "lens", domain: {}, targetDomain: {},
  mapping: { id: { op: "field", path: "id" }, status: { op: "field", path: "status" } }, ...extra,
});
const V1_TEXT = "apiVersion: contractlens.io/v1\nname: order-view # shown in the portal\nsource: erp#Order\ntarget: portal#OrderView\nmode: lens\npreserve: [id, status]\nmapping:\n  id: {op: field, path: id}\n  status: {op: field, path: status}\n";
const V2_TEXT = V1_TEXT.replace("preserve: [id, status]\n", "preserve:\n  - id\n  - path: status\n    equiv: [[pending, reserved]]\nlossPolicy: {allow: [memo], complement: disabled}\n");

export const PROJECT = {
  id: "prj_g", name: "Billing", createdAt: T0, createdBy: "ann", aiConsent: "off", allowSelfApproval: false, policyVersion: 3,
  members: { ann: "Owner", bob: "Admin", rae: "Reviewer", dev: "Developer", ops: "Operator", "svc:svp_1": "Service" },
};
export const POLICY = {
  aiConsent: "off", allowSelfApproval: false, requireVerified: true, strictGate: false, requireSignature: false, domainReviewers: ["rae"],
  retention: { evidenceDays: 30, rawDays: 7, auditDays: 90 }, version: 3, hash: `sha256:${"5".repeat(64)}`, updatedAt: T0, updatedBy: "ann",
};
export const WEAKENINGS = [
  { kind: "loss_allowed", at: "/lossPolicy/allow/memo", detail: "losing 'memo' is allowed" },
  { kind: "equivalence_widened", at: "/preserve/status", detail: "'status' treats as equal: pending = reserved" },
];
const request = (id: string, extra: object) => ({
  id, projectId: "prj_g", action: "loss-acceptance", targetKind: "mapping_revision", targetId: "mrev_2", targetDigest: DIGEST, weakenings: WEAKENINGS,
  reason: "The portal shows both as open", requestedBy: "dev", createdAt: T0, expiresAt: T0 + 86_400_000, state: "pending", expired: false,
  approvedBy: null, approvedAt: null, deniedBy: null, deniedAt: null, ...extra,
});
export const PENDING = request("apreq_1", {});
export const EXPORT = request("apreq_2", { action: "compile-unverified", targetKind: "mapping_version", targetId: "mver_1", weakenings: null, reason: "Demo build", requestedBy: "bob" });
const DENIED = request("apreq_3", { state: "denied", deniedBy: "rae", deniedAt: T0 + 5, decisionNote: "Keep them apart" });

const IR = {
  kind: "contractlens.schema-ir/v1", name: "erp", format: "jsonschema", unsupported: [], diagnostics: [],
  entities: { Order: { kind: "record", closed: true, fields: [
    { name: "id", type: { kind: "string" }, required: true, nullable: false, annotations: { identity: true } },
    { name: "status", type: { kind: "enum", values: ["pending", "reserved", "shipped"] }, required: true, nullable: false },
    { name: "memo", type: { kind: "string" }, required: false, nullable: true, annotations: { pii: true } },
    { name: "amount", type: { kind: "decimal", precision: 12, scale: 2 }, required: true, nullable: false },
  ] } },
};
const VERSION = { id: "mver_1", projectId: "prj_g", mappingId: "map_g", revisionId: "mrev_1", revision: 1, irDigest: DIGEST, approvedBy: "rae", approvedAt: T0, revisionAuthor: "dev", baseVersionId: null, weakenings: [], domainReview: null, text: V1_TEXT };
export const ANNOTATION_SET = {
  id: "annset_1", projectId: "prj_g", schemaId: "sch_e", schemaRevisionId: "srev_e", sourceDigest: "sha256:e", state: "pending", createdBy: "dev", createdAt: T0, note: "Agreed with finance",
  fields: { "Order.amount": { unit: "EUR", meaning: "Gross total" } }, approvedBy: null, approvedAt: null, revokedBy: null, revokedAt: null,
};
const SERVICE = { id: "svp_1", projectId: "prj_g", name: "ci-main", principal: "svc:svp_1", role: "Service", createdAt: T0, createdBy: "ann", expiresAt: 4_000_000_000_000, revokedAt: null };
const EVENTS = [
  { id: "aud_1", projectId: "prj_g", at: T0, principal: "ann", action: "project.create", target: "prj_g", details: {} },
  { id: "aud_2", projectId: "prj_g", at: T0 + 1000, principal: "ann", action: "project.policy", target: "prj_g", details: { version: 2, changes: { strictGate: { from: true, to: false } } } },
  { id: "aud_3", projectId: "prj_g", at: T0 + 2000, principal: "rae", action: "mapping.approve", target: "mver_1", details: { revisionId: "mrev_1" } },
];
export const QUOTA = { projectId: "prj_g", limits: { maxQueuedJobs: 100, maxRunningJobs: 4, maxStorageBytes: 1073741824, maxModelCallsPerDay: 200 }, overrides: {}, usage: { storageBytes: 402653184, modelCallsToday: 12 } };

const ROUTES: Record<string, unknown> = {
  "/v1/projects": page1([{ id: "prj_g", name: "Billing" }]),
  "/v1/projects/prj_g": PROJECT,
  "/v1/projects/prj_g/policy": POLICY,
  "/v1/projects/prj_g/policy/versions": page1([{ id: "policy_2", projectId: "prj_g", version: 3, hash: "x", changedBy: "ann", changedAt: T0, policy: {}, changes: { strictGate: { from: true, to: false }, domainReviewers: { from: [], to: ["rae"] } } }]),
  "/v1/projects/prj_g/approval-requests": page1([DENIED, EXPORT, PENDING]),
  "/v1/approval-requests/apreq_1": PENDING,
  "/v1/approval-requests/apreq_2": EXPORT,
  "/v1/approval-requests/apreq_3": DENIED,
  "/v1/projects/prj_g/mappings": page1([{ id: "map_g", name: "order-view", projectId: "prj_g", latestRevision: 2 }]),
  "/v1/mappings/map_g": { id: "map_g", name: "order-view", projectId: "prj_g", latestRevision: 2 },
  "/v1/mappings/map_g/revisions": page1([
    { id: "mrev_1", projectId: "prj_g", mappingId: "map_g", revision: 1, ok: true, irDigest: DIGEST, diagnostics: [], createdBy: "dev", createdAt: T0, text: V1_TEXT, sourceSchemaRevisionId: "srev_e", spec: spec({ preserve: ["id", "status"], lossPolicy: { allow: [], prohibited: [], complement: "disabled" } }) },
    { id: "mrev_2", projectId: "prj_g", mappingId: "map_g", revision: 2, ok: true, irDigest: DIGEST, diagnostics: [], createdBy: "dev", createdAt: T0, text: V2_TEXT, sourceSchemaRevisionId: "srev_e", spec: spec({ preserve: ["id", { path: "status", equiv: [["pending", "reserved"]] }], lossPolicy: { allow: ["memo"], prohibited: [], complement: "disabled" } }) },
  ]),
  "/v1/mappings/map_g/versions": page1([VERSION]),
  "/v1/mapping-versions/mver_1": VERSION,
  "/v1/mapping-versions/mver_1/jobs": page1([]),
  "/v1/capabilities": { defaultProfile: { maxVectorItems: 8 }, compileTargets: ["wasm"] },
  "/v1/toolchains": { semantics: "cl-sem-1", compiler: "0.1.0", solver: { name: "z3", version: "4.13.3" } },
  "/v1/projects/prj_g/schemas": page1([{ id: "sch_e", name: "erp", latestRevisionId: "srev_e", latestRevision: 1 }]),
  "/v1/schemas/sch_e/revisions": page1([{ id: "srev_e", revision: 1 }]),
  "/v1/schema-revisions/srev_e": { id: "srev_e", revision: 1, format: "jsonschema", sourceDigest: "sha256:e", ir: IR, diagnostics: [] },
  "/v1/schema-revisions/srev_e/annotation-sets": page1([ANNOTATION_SET]),
  "/v1/projects/prj_g/service-principals": page1([SERVICE]),
  "/v1/projects/prj_g/quota": QUOTA,
  "/v1/projects/prj_g/audit": page1(EVENTS, "bmV4dA"),
};

const denied = (detail: string) => ({ status: 403, body: { code: "POLICY_DENIED", detail } });

export interface Recorded { sent: Array<{ method: string; path: string; body: any }> }

/** Serve the recordings; mutations are answered by `answer` and remembered in `sent`. */
export async function mockGov(
  page: Page,
  { manager = false, operator = false, answer = {}, routes = {} }: { manager?: boolean; operator?: boolean; answer?: Record<string, { status?: number; body: unknown }>; routes?: Record<string, unknown> } = {},
): Promise<Recorded> {
  const rec: Recorded = { sent: [] };
  await page.route("**/api/**", async (route) => {
    const req = route.request();
    const path = new URL(req.url()).pathname.replace(/^\/api/, "");
    const json = (status: number, body: unknown) => route.fulfill({ status, contentType: status < 400 ? "application/json" : "application/problem+json", body: JSON.stringify(body) });
    if (req.method() !== "GET") {
      rec.sent.push({ method: req.method(), path, body: req.postDataJSON() });
      const a = answer[path] ?? denied("not recorded");
      return json(a.status ?? 200, a.body);
    }
    if (path === "/v1/worker-pools") return operator ? json(200, { pools: [] }) : json(403, denied("operator role required").body);
    if (!manager && /\/(service-principals|audit)$/.test(path)) return json(403, denied("role Reviewer may not perform this action").body);
    if (path.endsWith("/audit/export")) return route.fulfill({ status: 200, contentType: "application/x-ndjson", body: EVENTS.map((e) => JSON.stringify(e)).join("\n") });
    const body = routes[path] ?? ROUTES[path];
    return body === undefined ? json(404, { code: "NOT_FOUND", detail: `not recorded: ${path}` }) : json(200, body);
  });
  return rec;
}
