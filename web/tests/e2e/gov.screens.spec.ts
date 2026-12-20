// Governance screens with recorded responses, in English and Russian: the contract editor,
// approval requests, annotation review, project settings and audit. Weakenings and refusals
// are explicit, nothing is applied by itself, a token is shown once, and axe finds no
// serious violation (CL-FR-01, CL-FR-08, CL-FR-10, CL-FR-18, CL-FR-32, CL-FR-37, CL-NFR-17,
// CL-NFR-19).
import { expect, test, type Page } from "@playwright/test";
import { ANNOTATION_SET, EXPORT, mockGov, PENDING, POLICY, PROJECT } from "./gov.fixtures";
import { expectAccessible, expectNeverGreen, expectNothingGreen, fill, langOf, msg, press, tabTo } from "./helpers";

const REFUSAL = "separation of duties: a loss acceptance is reviewed by someone other than its requester and the revision's author";

/** The page never scrolls sideways at phone width. */
async function expectFitsPhone(page: Page) {
  await page.setViewportSize({ width: 360, height: 740 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(0);
}

test("contract editor: a weakening is named before saving, and only the contract text changes", async ({ page }, info) => {
  const lang = langOf(info);
  const m = (k: string, v = {}) => msg(lang, k, v);
  const saved = { id: "mrev_3", revision: 3, ok: true, spec: {} };
  const rec = await mockGov(page, { answer: { "/v1/mappings/map_g/revisions": { status: 201, body: saved } } });
  await page.goto("/mappings/map_g/contract");
  await expect(page.getByRole("heading", { name: m("policy.reviewNeeded", { n: 2 }) })).toBeVisible();
  await page.getByLabel(m("policy.startFrom")).selectOption("mrev_1");
  await expect(page.getByText(m("policy.weakensNothing"))).toBeVisible();

  await tabTo(page, page.getByLabel(m("policy.preserveField", { path: "status" })));
  await page.keyboard.press("Space");
  await expect(page.locator("[data-weakens='1']")).toContainText(m("policy.weakensCount", { n: 1 }));
  const changes = page.getByRole("list", { name: m("policy.impactTitle") });
  await expect(changes.locator("[data-effect='weakens']")).toContainText(m("approvals.change.preserve_removed"));
  await expect(page.getByText(m("approvals.whoNamed"))).toBeVisible();
  await page.getByLabel(m("policy.lossField", { path: "id" })).selectOption("prohibited");
  await expect(changes.locator("[data-effect='strengthens']")).toContainText(m("approvals.tighter.prohibition_removed"));
  await expectAccessible(page, "contract editor");
  await expectNeverGreen(page);

  await press(page, page.getByRole("button", { name: m("mapping.saveRevision") }));
  // The recorded answer does not echo the contract: the difference is reported, not hidden.
  await expect.poll(() => rec.sent.length).toBe(1);
  const text: string = rec.sent[0].body.text;
  expect(text).toContain("name: order-view # shown in the portal\n");
  expect(text).toContain("preserve: [id]\nlossPolicy:\n  prohibited: [id]\n  complement: disabled\nmapping:\n  id: {op: field, path: id}\n");
  expect(rec.sent.map((s) => s.path)).toEqual(["/v1/mappings/map_g/revisions"]);
});

test("contract editor: personal data and unfinished complements are called out", async ({ page }, info) => {
  const lang = langOf(info);
  const m = (k: string, v = {}) => msg(lang, k, v);
  await mockGov(page);
  await page.goto("/mappings/map_g/contract");
  await page.getByLabel(m("policy.complementField", { path: "memo" })).check();
  await expect(page.getByText(m("policy.piiInComplement", { paths: "memo" }))).toBeVisible();
  await expect(page.getByText(m("policy.needKey"))).toBeVisible();
  await expect(page.getByText(m("policy.storageOff"))).toBeVisible();
  await expect(page.getByRole("button", { name: m("mapping.saveRevision") })).toBeDisabled();
  await expectAccessible(page, "complement");
  await expectFitsPhone(page);
});

test("a weakening refused on the mapping screen leads to its review", async ({ page }, info) => {
  const lang = langOf(info);
  await mockGov(page, { answer: { "/v1/mappings/map_g/approve": { status: 403, body: { code: "APPROVAL_REQUIRED", detail: "this revision weakens the contract", errors: PENDING.weakenings } } } });
  await page.goto("/mappings/map_g");
  await page.getByRole("button", { name: msg(lang, "mapping.approve") }).first().click();
  const alert = page.getByRole("alert").filter({ hasText: msg(lang, "approvals.weakensRefused") });
  await expect(alert).toContainText("/preserve/status");
  await expect(alert.getByRole("link", { name: msg(lang, "approvals.openContract") })).toHaveAttribute("href", "/mappings/map_g/contract");
  await expectAccessible(page, "refused approval");
});

test("approval requests: list, filter and a new request", async ({ page }, info) => {
  const lang = langOf(info);
  const m = (k: string, v = {}) => msg(lang, k, v);
  const rec = await mockGov(page, { answer: { "/v1/projects/prj_g/approval-requests": { status: 201, body: PENDING } } });
  await page.goto("/projects/prj_g/approvals");
  await expect(page.locator("tbody tr")).toHaveCount(3);
  await page.getByLabel(m("approvals.filter")).selectOption("pending");
  await expect(page.locator("tbody tr")).toHaveCount(2);
  await expectNothingGreen(page);
  await expectAccessible(page, "approval requests");
  await page.getByRole("combobox", { name: m("approvals.mapping"), exact: true }).selectOption("map_g");
  await page.getByRole("combobox", { name: m("approvals.targetRevision"), exact: true }).selectOption("mrev_2");
  await fill(page, page.getByLabel(m("approvals.requestReason")), "Both are open");
  await press(page, page.getByRole("button", { name: m("approvals.send") }));
  await expect(page).toHaveURL(/\/approvals\/apreq_1$/);
  expect(rec.sent[0].body).toEqual({ action: "loss-acceptance", targetId: "mrev_2", reason: "Both are open", ttlSeconds: 86400 });
  await page.goto("/projects/prj_g/approvals");
  await expectFitsPhone(page);
});

test("approval request: semantic diff, reason for a rejection, and the server's refusal", async ({ page }, info) => {
  const lang = langOf(info);
  const m = (k: string, v = {}) => msg(lang, k, v);
  const rec = await mockGov(page, { answer: {
    "/v1/approval-requests/apreq_1/approve": { status: 403, body: { code: "POLICY_DENIED", detail: REFUSAL } },
    "/v1/approval-requests/apreq_1/deny": { body: { ...PENDING, state: "denied", deniedBy: "rae" } },
  } });
  await page.goto("/approvals/apreq_1");
  const diff = page.getByRole("list", { name: m("approvals.diffTitle") });
  await expect(diff.locator("[data-effect='weakens']")).toHaveCount(2);
  await expect(diff).toContainText("pending = reserved");
  await expect(page.getByText(m("approvals.dutyLoss"))).toBeVisible();
  await expect(page.getByRole("button", { name: m("approvals.reject") })).toBeDisabled();
  await press(page, page.getByRole("button", { name: m("approvals.approve") }));
  await expect(page.getByRole("alert").filter({ hasText: REFUSAL })).toContainText(m("error.POLICY_DENIED"));
  await expectAccessible(page, "approval request");
  await expectNothingGreen(page);
  await fill(page, page.getByLabel(m("approvals.decisionNote")), "Keep them apart");
  await press(page, page.getByRole("button", { name: m("approvals.reject") }));
  await expect.poll(() => rec.sent.at(-1)).toEqual({ method: "POST", path: "/v1/approval-requests/apreq_1/deny", body: { note: "Keep them apart" } });
  await expectFitsPhone(page);
});

test("the requester cannot approve their own request", async ({ page }, info) => {
  const lang = langOf(info);
  // The only member with rights to manage is the one who asked.
  await mockGov(page, { manager: true, routes: { "/v1/projects/prj_g": { ...PROJECT, members: { bob: "Admin", rae: "Reviewer" } } } });
  await page.goto("/approvals/apreq_2");
  expect(EXPORT.requestedBy).toBe("bob");
  await expect(page.getByText(msg(lang, "approvals.dutySelf"))).toBeVisible();
  await expect(page.getByRole("button", { name: msg(lang, "approvals.approve") })).toBeDisabled();
  await expect(page.getByText(msg(lang, "approvals.unverifiedWarning"))).toBeVisible();
  await expectAccessible(page, "own request");
});

test("approval history: revoking a version needs a reason", async ({ page }, info) => {
  const lang = langOf(info);
  const rec = await mockGov(page, { answer: { "/v1/mapping-versions/mver_1/revoke": { body: {} } } });
  await page.goto("/mappings/map_g/contract");
  const card = page.getByRole("article", { name: msg(lang, "approvals.versionOf", { n: 1 }) });
  await press(page, card.getByRole("button", { name: msg(lang, "approvals.revoke") }));
  const reason = card.getByLabel(msg(lang, "approvals.reasonRequired"));
  await expect(reason).toBeFocused();
  await expect(card.getByRole("button", { name: msg(lang, "approvals.revoke") })).toBeDisabled();
  await page.keyboard.insertText("Wrong unit");
  await press(page, card.getByRole("button", { name: msg(lang, "approvals.revoke") }));
  await expect.poll(() => rec.sent).toEqual([{ method: "POST", path: "/v1/mapping-versions/mver_1/revoke", body: { reason: "Wrong unit" } }]);
});

test("annotations: review shows imported and proposed values; a proposal is bound to the revision", async ({ page }, info) => {
  const lang = langOf(info);
  const m = (k: string, v = {}) => msg(lang, k, v);
  const rec = await mockGov(page, { answer: {
    "/v1/annotation-sets/annset_1/approve": { body: { ...ANNOTATION_SET, state: "approved", staleMappingVersions: [{ mappingVersionId: "mver_1" }] } },
    "/v1/schema-revisions/srev_e/annotation-sets": { status: 201, body: { ...ANNOTATION_SET, id: "annset_2" } },
  } });
  await page.goto("/projects/prj_g/annotations");
  const card = page.getByRole("article", { name: m("annotations.setBy", { by: "dev" }) });
  await expect(card).toContainText("Gross total");
  await press(page, card.getByRole("button", { name: m("approvals.approve") }));
  expect(rec.sent).toEqual([]);
  await expect(card).toContainText(m("annotations.approveText"));
  await expectAccessible(page, "annotations");
  await press(page, card.getByRole("button", { name: m("annotations.approveConfirm") }));
  await expect(card.getByRole("status")).toHaveText(m("annotations.staleCount", { n: 1 }));

  await page.getByRole("combobox", { name: m("annotations.field"), exact: true }).selectOption("Order.memo");
  await expect(page.getByLabel(m("annotations.key.pii"))).toBeChecked();
  await fill(page, page.getByLabel(m("annotations.key.meaning")), "Free text from sales");
  await press(page, page.getByRole("button", { name: m("annotations.addField") }));
  await press(page, page.getByRole("button", { name: m("annotations.submit", { n: 1 }) }));
  await expect.poll(() => rec.sent.at(-1)?.body).toEqual({ fields: { "Order.memo": { pii: true, meaning: "Free text from sales" } }, schemaDigest: "sha256:e", note: null });
  await expectFitsPhone(page);
});

test("settings: a relaxed policy is spelled out and sent with its base version", async ({ page }, info) => {
  const lang = langOf(info);
  const m = (k: string, v = {}) => msg(lang, k, v);
  const rec = await mockGov(page, { manager: true, answer: { "/v1/projects/prj_g/policy": { body: { ...POLICY, version: 4 } } } });
  await page.goto("/projects/prj_g/settings");
  await page.getByRole("radio", { name: m("policy.consent.external") }).check();
  await page.getByLabel(m("policy.auditDays")).fill("180");
  const pending = page.getByRole("status").filter({ hasText: m("policy.pending", { n: 4 }) });
  await expect(pending).toContainText(m("policy.relaxes"));
  const save = page.getByRole("button", { name: m("policy.save") });
  await expect(save).toBeDisabled();
  await page.getByLabel(m("policy.agree")).check();
  await expectAccessible(page, "settings");
  await press(page, save);
  await expect.poll(() => rec.sent).toEqual([{ method: "PUT", path: "/v1/projects/prj_g/policy", body: { baseVersion: 3, aiConsent: "external", retention: { evidenceDays: 30, rawDays: 7, auditDays: 180 } } }]);
  await expect(page.getByText(m("quota.operatorOnly"))).toBeVisible();
  await expectNothingGreen(page);
  await expectFitsPhone(page);
});

test("settings: a service token is shown once and stored nowhere", async ({ page }, info) => {
  const lang = langOf(info);
  const m = (k: string, v = {}) => msg(lang, k, v);
  const token = "clsp_1_not-a-real-secret";
  const rec = await mockGov(page, { manager: true, answer: { "/v1/projects/prj_g/service-principals": { status: 201, body: { id: "svp_2", name: "nightly", role: "Service", token } } } });
  const logs: string[] = [];
  page.on("console", (c) => logs.push(c.text()));
  await page.goto("/projects/prj_g/settings");
  const section = page.getByRole("region", { name: m("members.serviceTitle") });
  await fill(page, section.getByLabel(m("members.serviceName")), "nightly");
  await press(page, section.getByRole("button", { name: m("members.createService") }));
  await expect(section.getByText(token)).toBeVisible();
  expect(rec.sent[0].body).toEqual({ name: "nightly", role: "Service", ttlSeconds: 30 * 86400 });
  await expectAccessible(page, "service token");
  const kept = await page.evaluate(() => JSON.stringify([{ ...localStorage }, { ...sessionStorage }, location.href, document.cookie]));
  expect(kept).not.toContain(token);
  expect(logs.join("\n")).not.toContain(token);
  await press(page, section.getByRole("button", { name: m("members.tokenStored") }));
  await expect(page.getByText(token)).toHaveCount(0);
});

test("settings without the right to manage: readable, disabled, with the reason", async ({ page }, info) => {
  const lang = langOf(info);
  const m = (k: string, v = {}) => msg(lang, k, v);
  await mockGov(page, { operator: true });
  await page.goto("/projects/prj_g/settings");
  await expect(page.getByText(m("policy.needManager"))).toBeVisible();
  await expect(page.getByLabel(m("policy.field.strictGate"))).toBeDisabled();
  await expect(page.getByText(m("members.needManager"))).toHaveCount(2);
  await expect(page.getByRole("button", { name: m("members.add") })).toHaveCount(0);
  await expect(page.getByRole("button", { name: m("quota.save") })).toBeVisible();
  await expectAccessible(page, "read-only settings");
});

test("audit: filter, export and further pages; closed to other roles", async ({ page }, info) => {
  const lang = langOf(info);
  const m = (k: string, v = {}) => msg(lang, k, v);
  await mockGov(page, { manager: true });
  await page.goto("/projects/prj_g/audit");
  await expect(page.getByText(m("audit.loadedMore", { n: 3, shown: 3 }))).toBeVisible();
  await fill(page, page.getByLabel(m("audit.filter")), "rae");
  await expect(page.locator("tbody tr")).toHaveCount(1);
  await expect(page.getByRole("button", { name: m("audit.more") })).toBeVisible();
  await expectAccessible(page, "audit");
  const download = page.waitForEvent("download");
  await press(page, page.getByRole("button", { name: m("audit.export") }));
  expect((await download).suggestedFilename()).toBe("prj_g-audit.ndjson");
  await expectFitsPhone(page);

  await page.unrouteAll();
  await mockGov(page);
  await page.goto("/projects/prj_g/audit");
  await expect(page.getByText(m("audit.needManager"))).toBeVisible();
  await expect(page.getByRole("button", { name: m("audit.export") })).toHaveCount(0);
});

test("every governance screen is accessible in the dark theme too", async ({ page }) => {
  await mockGov(page, { manager: true, operator: true });
  await page.emulateMedia({ colorScheme: "dark" });
  for (const url of ["/mappings/map_g/contract", "/projects/prj_g/approvals", "/approvals/apreq_1", "/projects/prj_g/annotations", "/projects/prj_g/settings", "/projects/prj_g/audit"]) {
    await page.goto(url);
    await expect(page.locator("main button").filter({ visible: true }).first()).toBeVisible();
    await page.waitForLoadState("networkidle");
    await expectAccessible(page, `${url} (dark)`);
  }
});
