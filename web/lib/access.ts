// What the signed-in person may do, as far as the API tells (spec §17.3 project roles).
// The server does not report the caller's id or role, so both are narrowed from evidence:
// the project's members, whether a Manage-only listing is served, and ids the server wrote
// on documents this person created. A question that stays open is "unknown": the control is
// offered and the server decides. Nothing here grants anything (CL-FR-01).

export const ROLES = ["Owner", "Admin", "Reviewer", "Developer", "Operator", "Service"] as const;
export type Role = (typeof ROLES)[number];
export type Perm = "read" | "write" | "approve" | "manage" | "operate";
export type Answer = "yes" | "no" | "unknown";
type Json = Record<string, any>;

/** `allows` of crates/server/src/auth.rs. */
const ALLOWED: Record<Perm, readonly Role[]> = {
  read: ["Owner", "Admin", "Reviewer", "Developer", "Service"],
  write: ["Owner", "Admin", "Developer", "Service"],
  approve: ["Owner", "Admin", "Reviewer"],
  manage: ["Owner", "Admin"],
  operate: ["Owner", "Admin", "Developer", "Operator", "Service"],
};

export const allows = (role: Role, perm: Perm): boolean => ALLOWED[perm].includes(role);
/** Prefix of service principal member ids. */
export const SERVICE_PREFIX = "svc:";
/** Principal id of the single user of a personal-mode server, who may do everything. */
export const LOCAL = "local";

export interface Caller {
  /** The caller's principal id when it can be told, else null. */
  id: string | null;
  /** Roles the caller may have. */
  roles: Role[];
}

const isRole = (r: unknown): r is Role => (ROLES as readonly unknown[]).includes(r);

export function membersOf(project: Json | null | undefined): Array<{ id: string; role: string }> {
  return Object.entries(project?.members ?? {}).map(([id, role]) => ({ id, role: String(role) })).sort((a, b) => a.id.localeCompare(b.id));
}

/** `manage`: whether a Manage-only listing was served (null: not known yet). */
export function callerOf(project: Json | null | undefined, manage: boolean | null, knownId: string | null = null): Caller {
  const members = membersOf(project).filter((m): m is { id: string; role: Role } => isRole(m.role));
  const known = members.find((m) => m.id === knownId);
  if (known) return { id: known.id, roles: [known.role] };
  // The project document was served, so the caller can read it.
  const fit = members.filter((m) => allows(m.role, "read") && (manage === null || allows(m.role, "manage") === manage));
  if (fit.length === 0) return { id: null, roles: manage === null ? [...ROLES] : ROLES.filter((r) => allows(r, "read") && allows(r, "manage") === manage) };
  return { id: fit.length === 1 ? fit[0].id : null, roles: [...new Set(fit.map((m) => m.role))] };
}

const answer = (roles: Role[], ok: (r: Role) => boolean): Answer => (roles.every(ok) ? "yes" : roles.some(ok) ? "unknown" : "no");

export const can = (c: Caller, perm: Perm): Answer => answer(c.roles, (r) => allows(r, perm));
export const isOwner = (c: Caller): Answer => answer(c.roles, (r) => r === "Owner");

/** People who may review a contract weakening: approvers, limited to the designated domain
 *  reviewers when the policy names any, without the revision's author. */
export function eligibleReviewers(project: Json | null | undefined, policy: Json | null | undefined, author?: string | null, requester?: string | null): string[] {
  const named: string[] = policy?.domainReviewers ?? [];
  return membersOf(project)
    .filter((m) => isRole(m.role) && allows(m.role, "approve") && (named.length === 0 || named.includes(m.id)))
    .filter((m) => m.id === LOCAL || (m.id !== author && m.id !== requester))
    .map((m) => m.id);
}

/** Why the caller cannot approve this request (an i18n key), or null when nothing known
 *  forbids it. Mirrors `decide` of crates/server/src/api_policy.rs; the server decides. */
export function approveBlock(c: Caller, request: Json, policy: Json | null | undefined, author?: string | null): string | null {
  if (can(c, "approve") === "no") return "approvals.needApprover";
  if (c.id === null || c.id === LOCAL) return null;
  if (request.action === "loss-acceptance") {
    if (c.id === request.requestedBy || c.id === author) return "approvals.dutyLoss";
    const named: string[] = policy?.domainReviewers ?? [];
    return named.length > 0 && !named.includes(c.id) ? "approvals.notDomainReviewer" : null;
  }
  return c.id === request.requestedBy && policy?.allowSelfApproval === false ? "approvals.dutySelf" : null;
}

/** Why the caller cannot approve this annotation set, or null. */
export function annotationBlock(c: Caller, set: Json, project: Json | null | undefined): string | null {
  if (can(c, "approve") === "no") return "annotations.needApprover";
  return c.id !== null && c.id !== LOCAL && c.id === set.createdBy && project?.allowSelfApproval !== true ? "annotations.duty" : null;
}

const POLICY_WEAKER: Record<string, (from: unknown, to: unknown) => boolean> = {
  allowSelfApproval: (_, to) => to === true,
  requireVerified: (_, to) => to === false,
  strictGate: (_, to) => to === false,
  requireSignature: (_, to) => to === false,
  aiConsent: (from, to) => ["off", "local", "external"].indexOf(String(to)) > ["off", "local", "external"].indexOf(String(from)),
  domainReviewers: (_, to) => Array.isArray(to) && to.length === 0,
};

/** The fields of `next` that differ from `prev`, and whether each relaxes a safeguard. */
export function policyChanges(prev: Json, next: Json): Array<{ field: string; from: unknown; to: unknown; weaker: boolean }> {
  return Object.keys(next)
    .filter((k) => JSON.stringify(prev[k]) !== JSON.stringify(next[k]))
    .map((field) => ({ field, from: prev[field], to: next[field], weaker: POLICY_WEAKER[field]?.(prev[field], next[field]) ?? false }));
}
