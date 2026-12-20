// What the UI may conclude about the caller, and who may decide (CL-FR-01, CL-FR-10).
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, test } from "vitest";
import { allows, annotationBlock, approveBlock, callerOf, can, eligibleReviewers, isOwner, policyChanges, ROLES } from "@/lib/access";
import messages from "@/lib/messages.json";

const repo = join(__dirname, "..", "..", "..");
const project = { members: { ann: "Owner", bob: "Admin", rae: "Reviewer", dev: "Developer", ops: "Operator", "svc:svp_1": "Service" } };
const PERMS = ["read", "write", "approve", "manage", "operate"] as const;

describe("roles", () => {
  test("the role table is the server's", () => {
    const rs = readFileSync(join(repo, "crates/server/src/auth.rs"), "utf8");
    for (const p of PERMS) {
      const name = p[0].toUpperCase() + p.slice(1);
      const server = new RegExp(`Perm::${name} => matches!\\(role, ([^)]*)\\)`).exec(rs)![1].split("|").map((s) => s.trim());
      expect(ROLES.filter((r) => allows(r, p)).sort(), p).toEqual(server.sort());
    }
  });

  test("evidence narrows the caller; what stays open is unknown, not denied", () => {
    const manager = callerOf(project, true);
    expect(manager).toEqual({ id: null, roles: ["Owner", "Admin"] });
    expect([can(manager, "manage"), can(manager, "approve"), isOwner(manager)]).toEqual(["yes", "yes", "unknown"]);
    const other = callerOf(project, false);
    expect([can(other, "manage"), can(other, "approve"), can(other, "write")]).toEqual(["no", "unknown", "unknown"]);
    expect(callerOf(project, false, "rae")).toEqual({ id: "rae", roles: ["Reviewer"] });
    expect(callerOf({ members: { local: "Owner" } }, true)).toEqual({ id: "local", roles: ["Owner"] });
    expect(can(callerOf(undefined, null), "approve")).toBe("unknown");
  });
});

describe("separation of duties", () => {
  const as = (id: string) => callerOf(project, null, id);
  const loss = { action: "loss-acceptance", requestedBy: "dev" };
  const exp = { action: "compile-unverified", requestedBy: "bob" };

  test("weakenings need somebody else even where self-approval is allowed", () => {
    const policy = { allowSelfApproval: true, domainReviewers: [] };
    expect(approveBlock(as("dev"), loss, policy, "dev")).toBe("approvals.needApprover");
    expect(approveBlock(as("ann"), { ...loss, requestedBy: "ann" }, policy, "dev")).toBe("approvals.dutyLoss");
    expect(approveBlock(as("ann"), loss, policy, "ann")).toBe("approvals.dutyLoss");
    expect(approveBlock(as("rae"), loss, policy, "dev")).toBeNull();
    expect(approveBlock(as("rae"), loss, { domainReviewers: ["ann"] }, "dev")).toBe("approvals.notDomainReviewer");
  });

  test("an export request follows the policy; an unknown caller is left to the server", () => {
    expect(approveBlock(as("bob"), exp, { allowSelfApproval: false })).toBe("approvals.dutySelf");
    expect(approveBlock(as("bob"), exp, { allowSelfApproval: true })).toBeNull();
    expect(approveBlock(callerOf(project, true), exp, { allowSelfApproval: false })).toBeNull();
    expect(annotationBlock(as("bob"), { createdBy: "bob" }, { allowSelfApproval: false })).toBe("annotations.duty");
    expect(annotationBlock(as("rae"), { createdBy: "bob" }, { allowSelfApproval: false })).toBeNull();
  });

  test("reviewers exclude the author and respect the designated list", () => {
    expect(eligibleReviewers(project, { domainReviewers: [] }, "ann", "bob")).toEqual(["rae"]);
    expect(eligibleReviewers(project, { domainReviewers: ["dev", "rae"] })).toEqual(["rae"]);
    expect(eligibleReviewers({ members: { local: "Owner" } }, { domainReviewers: [] }, "local")).toEqual(["local"]);
  });
});

test("policy changes say which of them relax a safeguard", () => {
  const p = { aiConsent: "off", allowSelfApproval: false, requireVerified: true, retention: { auditDays: 90 } };
  expect(policyChanges(p, p)).toEqual([]);
  const changes = policyChanges(p, { aiConsent: "external", allowSelfApproval: true, requireVerified: true, retention: { auditDays: 30 } });
  expect(changes.map((c) => [c.field, c.weaker])).toEqual([["aiConsent", true], ["allowSelfApproval", true], ["retention", false]]);
  expect(policyChanges({ aiConsent: "local" }, { aiConsent: "off" })[0].weaker).toBe(false);
});

test("every governance value from the server is translated", () => {
  const rs = readFileSync(join(repo, "crates/server/src/api_policy.rs"), "utf8");
  const actions = [.../const ACTIONS[^=]*= \[([^\]]*)\]/.exec(rs)![1].matchAll(/"([^"]+)"/g)].map((m) => m[1]);
  expect(actions).toHaveLength(3);
  const fields = [.../fn policy_body[\s\S]*?json!\(\{([\s\S]*?)\}\)/.exec(rs)![1].matchAll(/"(\w+)":/g)].map((m) => m[1]);
  expect(fields.length).toBeGreaterThan(5);
  const schemas = JSON.parse(readFileSync(join(repo, "schemas/openapi.json"), "utf8")).components.schemas;
  const need = [
    ...actions.flatMap((a) => [`approvals.actions.${a}`, `approvals.actionHelp.${a}`]),
    ...["pending", "approved", "denied", "expired", "revoked", "active"].map((s) => `approvals.state.${s}`),
    ...["weakens", "strengthens", "check", "other"].map((s) => `approvals.effect.${s}`),
    ...[3600, 86400, 259200, 604800].map((s) => `approvals.ttl.${s}`),
    ...fields.map((f) => `policy.field.${f}`),
    ...["off", "local", "external"].flatMap((c) => [`policy.consent.${c}`, `policy.consentHelp.${c}`]),
    ...["low", "medium", "high", "critical"].map((s) => `policy.severityLevel.${s}`),
    ...["undeclared", "allowed", "prohibited"].map((s) => `policy.lossState.${s}`),
    ...ROLES.map((r) => `members.roleHelp.${r}`),
    ...Object.keys(schemas.QuotaReq.properties).map((l) => `quota.${l}`),
    ...Object.keys(schemas.Annotations.properties).map((a) => `annotations.key.${a}`),
  ];
  for (const lang of ["en", "ru"] as const) for (const k of need) expect(messages[lang] as Record<string, string>, k).toHaveProperty([k]);
});
