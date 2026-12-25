// Governance screens against a running contractlens-server in team mode, in English and Russian:
// an Owner, a Developer and a Reviewer, each signed in with their own token in their own browser.
// The refusals on the screen are the server's (CL-FR-01, CL-FR-08, CL-FR-10, CL-FR-18, CL-FR-32,
// CL-FR-37, CL-NFR-17, CL-NFR-19, CL-T-30).
import { readFileSync } from "node:fs";
import { expect, type Page } from "@playwright/test";
import { expectAccessible, expectNeverGreen, expectNothingGreen, fill, langOf, msg, press } from "./helpers";
import { FIXED, JOB_TIMEOUT, MAPPING } from "./live";
import { test } from "./team";

type Vars = Record<string, string | number>;

/** A refusal shown on the screen: its translated title and the server's own words. */
const refusal = (page: Page, detail: string | RegExp) => page.getByRole("alert").filter({ hasText: detail });

test("sign-in: nothing without a token, and no trace of a project for people outside it", async ({ page, team }, info) => {
  const t = (k: string, v?: Vars) => msg(langOf(info), k, v);
  const pid = await team.project("team-access");
  await page.goto(`/projects/${pid}/settings`);
  await expect(refusal(page, "UNAUTHENTICATED").first()).toContainText(t("error.UNAUTHENTICATED"));
  await expectAccessible(page, "not signed in");
  const outsider = await team.page("outsider");
  await outsider.goto(`/projects/${pid}/settings`);
  await expect(refusal(outsider, "NOT_FOUND").first()).toContainText(t("error.NOT_FOUND"));
  await expect(outsider.getByText("team-access")).toHaveCount(0);
  const dev = await team.page("dev");
  await dev.goto("/");
  await expect(dev.getByRole("link", { name: /^team-access/ }).first()).toBeVisible();
  // Without the token the tab keeps nothing it read before.
  await press(dev, dev.getByRole("link", { name: t("nav.settings") }));
  await press(dev, dev.getByRole("button", { name: t("settings.clear") }));
  await press(dev, dev.getByRole("link", { name: t("nav.projects") }));
  await expect(refusal(dev, "UNAUTHENTICATED")).toBeVisible();
  await expect(dev.getByRole("link", { name: /^team-access/ })).toHaveCount(0);
});

test("contract editor: a weakening is reviewed by someone else before it is approved and proved", async ({ team }, info) => {
  const t = (k: string, v?: Vars) => msg(langOf(info), k, v);
  const pid = await team.project("team-contract");
  const mapping = await team.api("dev").mapping(pid, MAPPING);
  await team.api("reviewer").approve(mapping);

  // The developer declares pending and reserved as equal and asks for the review.
  const dev = await team.page("dev");
  await dev.goto(`/mappings/${mapping.id}/contract`);
  await dev.locator("summary").filter({ hasText: /^status/ }).click();
  await dev.getByRole("button", { name: `${t("policy.addClass")} status` }).click();
  await fill(dev, dev.getByLabel(t("policy.classOf", { n: 1, path: "status" })), "pending\nreserved");
  await expect(dev.locator("[data-weakens='1']")).toContainText(t("policy.weakensCount", { n: 1 }));
  await expect(dev.getByRole("list", { name: t("policy.impactTitle") }).locator("[data-effect='weakens']")).toContainText(t("approvals.change.equivalence_widened"));
  await expectAccessible(dev, "contract editor");
  await press(dev, dev.getByRole("button", { name: t("mapping.saveRevision") }));
  await expect(dev.getByText(t("policy.savedAs", { n: 2 }))).toBeVisible();
  const review = dev.getByRole("region", { name: t("policy.reviewNeeded", { n: 2 }) });
  await expect(review).toContainText(`${t("approvals.eligible")}: leadreviewer`);
  await fill(dev, review.getByLabel(t("approvals.requestReason")), "Accounting shows both as open");
  await press(dev, review.getByRole("button", { name: t("approvals.sendLoss") }));
  await expect(dev).toHaveURL(/\/approvals\/apreq_[^/]+$/);

  // Their own request stays closed to them, also when the screen no longer knows their role.
  const approve = (p: Page) => p.getByRole("button", { name: t("approvals.approve"), exact: true });
  await expect(dev.getByRole("note").filter({ hasText: t("approvals.needApprover") })).toBeVisible();
  await expect(approve(dev)).toBeDisabled();
  await dev.reload();
  await press(dev, approve(dev));
  await expect(refusal(dev, "role Developer may not perform this action")).toContainText(t("error.POLICY_DENIED"));
  await expectAccessible(dev, "own approval request");

  const reviewer = await team.page("reviewer");
  await reviewer.goto(`/projects/${pid}/approvals`);
  const row = reviewer.getByRole("row").filter({ hasText: "Accounting shows both as open" });
  await expect(row).toContainText(t("approvals.state.pending"));
  await expect(row).toContainText("dev");
  await expectAccessible(reviewer, "approval requests");
  await press(reviewer, row.getByRole("link"));
  await expect(reviewer.getByRole("list", { name: t("approvals.recordedTitle") })).toContainText("pending = reserved");
  await expect(reviewer.getByRole("list", { name: t("approvals.diffTitle") }).locator("[data-effect='weakens']")).toHaveCount(1);
  await expectNothingGreen(reviewer);
  await fill(reviewer, reviewer.getByLabel(t("approvals.decisionNote")), "Agreed with accounting");
  await press(reviewer, approve(reviewer));
  await expect(reviewer.getByText(t("approvals.useLoss"))).toBeVisible();
  await expect(reviewer.getByText("Agreed with accounting")).toBeVisible();
  await press(reviewer, reviewer.getByRole("button", { name: t("mapping.approve") }));
  await expect(reviewer.getByText(t("approvals.revisionApproved"))).toBeVisible();
  await expectAccessible(reviewer, "approved request");

  await reviewer.goto(`/mappings/${mapping.id}/contract`);
  const card = reviewer.getByRole("article", { name: t("approvals.versionOf", { n: 2 }) });
  await expect(card).toContainText(t("approvals.domainReview"));
  await expect(card).toContainText(t("approvals.acceptedWeakenings", { n: 1 }));

  // What was accepted is now part of the contract, and the mapping can be proved under it.
  await dev.goto(`/mappings/${mapping.id}`);
  await press(dev, dev.locator(".version").first().getByRole("button", { name: t("mapping.verify"), exact: true }));
  await expect(dev.locator("p.verdict")).toHaveAttribute("data-verdict", "verified", { timeout: JOB_TIMEOUT });
  await expectNeverGreen(dev);
});

test("only a named domain reviewer accepts a weakening, and a rejection keeps its reason", async ({ team }, info) => {
  const t = (k: string, v?: Vars) => msg(langOf(info), k, v);
  const pid = await team.project("team-domain");
  await team.api("lead").call("PUT", `/projects/${pid}/policy`, { domainReviewers: ["lead"] });
  const mapping = await team.api("dev").mapping(pid, MAPPING);
  await team.api("reviewer").approve(mapping);
  await team.api("dev").call("POST", `/mappings/${mapping.id}/revisions`, { text: FIXED });

  const reviewer = await team.page("reviewer");
  await reviewer.goto(`/mappings/${mapping.id}`);
  await press(reviewer, reviewer.getByRole("button", { name: `${t("mapping.approve")} ${t("schema.revision")} 2` }));
  const refused = refusal(reviewer, t("approvals.weakensRefused"));
  await expect(refused.getByRole("list", { name: t("approvals.weakenings") })).toContainText("/preserve/status");
  await expect(reviewer.locator(".version")).toHaveCount(1);
  await expectAccessible(reviewer, "refused approval");
  await press(reviewer, refused.getByRole("link", { name: t("approvals.openContract") }));
  await expect(reviewer.getByText(t("approvals.whoNamed")).first()).toBeVisible();
  await expect(reviewer.getByRole("region", { name: t("policy.reviewNeeded", { n: 2 }) })).toContainText(`${t("approvals.eligible")}: lead`);

  // The developer asks through the list of requests.
  const dev = await team.page("dev");
  await dev.goto(`/projects/${pid}/approvals`);
  await expect(dev.getByText(t("approvals.empty"))).toBeVisible();
  await dev.getByRole("combobox", { name: t("approvals.mapping"), exact: true }).selectOption(mapping.id);
  await dev.getByRole("combobox", { name: t("approvals.targetRevision"), exact: true }).selectOption({ label: `${t("schema.revision")} 2` });
  await fill(dev, dev.getByLabel(t("approvals.requestReason")), "Both are open");
  await press(dev, dev.getByRole("button", { name: t("approvals.send") }));
  await expect(dev).toHaveURL(/\/approvals\/apreq_[^/]+$/);
  const request = new URL(dev.url()).pathname;

  await reviewer.goto(request);
  await press(reviewer, reviewer.getByRole("button", { name: t("approvals.approve"), exact: true }));
  await expect(refusal(reviewer, "only a domain reviewer of this project may accept contract weakenings")).toContainText(t("error.POLICY_DENIED"));

  const lead = await team.page("lead");
  await lead.goto(request);
  const reject = lead.getByRole("button", { name: t("approvals.reject") });
  await expect(reject).toBeDisabled();
  await fill(lead, lead.getByLabel(t("approvals.decisionNote")), "Finance needs the difference");
  await press(lead, reject);
  await expect(lead.getByText(t("approvals.deniedText"))).toBeVisible();
  await expectAccessible(lead, "rejected request");

  await dev.goto(`/projects/${pid}/approvals`);
  await dev.getByLabel(t("approvals.filter")).selectOption("denied");
  await press(dev, dev.getByRole("row").filter({ hasText: "Both are open" }).getByRole("link"));
  await expect(dev.getByText("Finance needs the difference")).toBeVisible();
  await expectNothingGreen(dev);
});

test("an unproved export needs another person's approval and stays marked", async ({ team }, info) => {
  const t = (k: string, v?: Vars) => msg(langOf(info), k, v);
  const pid = await team.project("team-export");
  const mapping = await team.api("dev").mapping(pid, MAPPING);
  const version = await team.api("reviewer").approve(mapping);
  const compile = { targets: ["python"], allowUnverified: true };
  expect((await team.api("dev").send("POST", `/mapping-versions/${version}/compile`, compile)).status()).toBe(403);

  const lead = await team.page("lead");
  await lead.goto(`/projects/${pid}/approvals`);
  await lead.getByRole("combobox", { name: t("approvals.action"), exact: true }).selectOption("compile-unverified");
  await lead.getByRole("combobox", { name: t("approvals.mapping"), exact: true }).selectOption(mapping.id);
  await lead.getByRole("combobox", { name: t("approvals.targetVersion"), exact: true }).selectOption(version);
  await fill(lead, lead.getByLabel(t("approvals.requestReason")), "Demo build");
  await press(lead, lead.getByRole("button", { name: t("approvals.send") }));
  await expect(lead).toHaveURL(/\/approvals\/apreq_[^/]+$/);
  // The Owner may approve, but not what the Owner asked for.
  await lead.reload();
  await expect(lead.getByRole("note").filter({ hasText: t("approvals.dutySelf") })).toBeVisible();
  await expect(lead.getByRole("button", { name: t("approvals.approve"), exact: true })).toBeDisabled();
  await expect(lead.getByText(t("approvals.unverifiedWarning"))).toBeVisible();
  await expectAccessible(lead, "own export request");

  const reviewer = await team.page("reviewer");
  await reviewer.goto(new URL(lead.url()).pathname);
  await press(reviewer, reviewer.getByRole("button", { name: t("approvals.approve"), exact: true }));
  await expect(reviewer.getByText(t("approvals.useExport"))).toBeVisible();
  const approvalRequestId = lead.url().split("/").pop()!;
  const job = await team.api("dev").call("POST", `/mapping-versions/${version}/compile`, { ...compile, approvalRequestId });
  const dev = await team.page("dev");
  await dev.goto(`/jobs/${job.id}`);
  await expect(dev.getByText(t("adapter.unverified"))).toBeVisible({ timeout: JOB_TIMEOUT });
  await expectNeverGreen(dev);
  await expectAccessible(dev, "unverified adapters");
});

test("approval history: a revocation keeps its reason and closes the version", async ({ team }, info) => {
  const t = (k: string, v?: Vars) => msg(langOf(info), k, v);
  const pid = await team.project("team-revoke");
  const mapping = await team.api("dev").mapping(pid, MAPPING);
  const version = await team.api("reviewer").approve(mapping);

  const reviewer = await team.page("reviewer");
  await reviewer.goto(`/mappings/${mapping.id}/contract`);
  const card = (p: Page) => p.getByRole("article", { name: t("approvals.versionOf", { n: 1 }) });
  await expect(card(reviewer)).toContainText(t("approvals.state.active"));
  await press(reviewer, card(reviewer).getByRole("button", { name: t("approvals.revoke") }));
  await expect(card(reviewer).getByLabel(t("approvals.reasonRequired"))).toBeFocused();
  await reviewer.keyboard.insertText("Wrong unit");
  await expectAccessible(reviewer, "revocation");
  await press(reviewer, card(reviewer).getByRole("button", { name: t("approvals.revoke") }));
  await expect(card(reviewer)).toContainText(t("approvals.state.revoked"));
  await expect(card(reviewer)).toContainText("Wrong unit");
  await expect(card(reviewer).getByRole("button")).toHaveCount(0);

  const dev = await team.page("dev");
  await dev.goto(`/mappings/${mapping.id}`);
  const v = dev.locator(`[data-version='${version}']`);
  await expect(v).toContainText(t("mapping.revoked"));
  await expect(v).toContainText("reviewer: Wrong unit");
  await expect(v.getByRole("button", { name: t("mapping.verify"), exact: true })).toHaveCount(0);
  await expect(v.getByRole("status")).toHaveText(t("mapping.revokedHint"));
  await expectAccessible(dev, "mapping with a revoked version");
  expect((await team.api("dev").send("POST", `/mapping-versions/${version}/verification-jobs`, {})).status()).toBe(409);
});

test("annotations: the author cannot approve them, and an approval makes the proof stale", async ({ team }, info) => {
  const t = (k: string, v?: Vars) => msg(langOf(info), k, v);
  const pid = await team.project("team-annotations");
  // Only the identifier is promised, so the mapping is proved without a weakening.
  const mapping = await team.api("dev").mapping(pid, MAPPING.replace("preserve: [order_id, status]", "preserve: [order_id]"));
  const job = await team.api("dev").verify(await team.api("reviewer").approve(mapping), "verified");

  const dev = await team.page("dev");
  await dev.goto(`/projects/${pid}/annotations`);
  await dev.getByRole("combobox", { name: t("annotations.schema"), exact: true }).selectOption({ label: "erp" });
  await expect(dev.getByText(t("annotations.none"))).toBeVisible();
  await dev.getByRole("combobox", { name: t("annotations.field"), exact: true }).selectOption("Order.amount");
  await expect(dev.getByLabel(t("annotations.key.unit"))).toHaveValue("currency");
  await fill(dev, dev.getByLabel(t("annotations.key.meaning")), "Gross total");
  await press(dev, dev.getByRole("button", { name: t("annotations.addField") }));
  await fill(dev, dev.getByLabel(t("annotations.note")), "Agreed with finance");
  await press(dev, dev.getByRole("button", { name: t("annotations.submit", { n: 1 }) }));
  const card = (p: Page) => p.getByRole("article", { name: t("annotations.setBy", { by: "dev" }) });
  await expect(card(dev)).toContainText(t("approvals.state.pending"));
  await expect(card(dev).getByRole("button", { name: t("approvals.approve") })).toBeDisabled();
  await expect(card(dev)).toContainText(t("annotations.needApprover"));
  await expectAccessible(dev, "proposed annotations");

  const reviewer = await team.page("reviewer");
  await reviewer.goto(`/projects/${pid}/annotations`);
  await reviewer.getByRole("combobox", { name: t("annotations.schema"), exact: true }).selectOption({ label: "erp" });
  await expect(card(reviewer)).toContainText("Gross total");
  await expect(card(reviewer)).toContainText("Agreed with finance");
  await press(reviewer, card(reviewer).getByRole("button", { name: t("approvals.approve") }));
  await expect(card(reviewer)).toContainText(t("annotations.approveText"));
  await press(reviewer, card(reviewer).getByRole("button", { name: t("annotations.approveConfirm") }));
  await expect(card(reviewer).getByRole("status")).toHaveText(t("annotations.staleCount", { n: 1 }));
  await expect(card(reviewer)).toContainText(t("approvals.state.approved"));
  await expectAccessible(reviewer, "approved annotations");

  await dev.goto(`/jobs/${job}`);
  await expect(dev.locator("p.verdict")).toHaveAttribute("data-verdict", "stale");
  await expect(dev.getByText(/annotation set annset_\w+ approved/)).toBeVisible();
  await expectNothingGreen(dev);
});

test("settings: a policy change is versioned, a stale one is refused, and roles decide who may", async ({ team }, info) => {
  const t = (k: string, v?: Vars) => msg(langOf(info), k, v);
  const pid = await team.project("team-settings");
  const lead = await team.page("lead");
  await lead.goto(`/projects/${pid}/settings`);
  await expect(lead.getByText(t("members.yourRole", { role: "Owner" }))).toBeVisible();
  const save = lead.getByRole("button", { name: t("policy.save") });
  await lead.getByLabel(t("policy.field.requireVerified")).uncheck();
  await expect(lead.getByRole("status").filter({ hasText: t("policy.pending", { n: 2 }) })).toContainText(t("policy.relaxes"));
  await expect(save).toBeDisabled();
  await lead.getByLabel(t("policy.agree")).check();
  await expectAccessible(lead, "settings");
  await press(lead, save);
  await expect(lead.getByLabel(t("policy.field.requireVerified"))).not.toBeChecked();
  await lead.locator("summary").filter({ hasText: t("policy.historyTitle") }).click();
  await expect(lead.getByRole("listitem").filter({ hasText: t("policy.versionN", { n: 2 }) }).first()).toContainText(t("policy.field.requireVerified"));

  // Someone else changes the policy while this form is open.
  await lead.getByLabel(t("policy.auditDays")).fill("180");
  await team.api("lead").call("PUT", `/projects/${pid}/policy`, { strictGate: true });
  await press(lead, save);
  await expect(refusal(lead, "the policy changed meanwhile")).toContainText(t("error.CONFLICT"));
  await expect(lead.getByText(t("policy.reloaded"))).toBeVisible();
  await expect(lead.getByLabel(t("policy.field.strictGate"))).toBeChecked();
  await expect(lead.getByLabel(t("policy.auditDays"))).toHaveValue("90");

  // The last Owner stays; a new member gets a role and loses it again.
  const members = lead.getByRole("region", { name: t("members.title") });
  await expect(members.getByRole("row").filter({ hasText: "lead" })).toContainText(t("members.lastOwner"));
  await fill(lead, members.getByLabel(t("members.newPrincipal")), "outsider");
  await members.getByRole("combobox", { name: t("members.role"), exact: true }).selectOption("Reviewer");
  await press(lead, members.getByRole("button", { name: t("members.add") }));
  const added = members.getByRole("row").filter({ hasText: "outsider" });
  await expect(added).toContainText(t("members.roleHelp.Reviewer"));
  await team.api("outsider").call("GET", `/projects/${pid}`);
  await press(lead, added.getByRole("button", { name: t("members.remove") }));
  await press(lead, added.getByRole("button", { name: t("members.remove"), exact: true }));
  await expect(added).toHaveCount(0);
  expect((await team.api("outsider").send("GET", `/projects/${pid}`)).status()).toBe(404);

  const dev = await team.page("dev");
  await dev.goto(`/projects/${pid}/settings`);
  await expect(dev.getByText(t("policy.needManager"))).toBeVisible();
  await expect(dev.getByLabel(t("policy.field.strictGate"))).toBeDisabled();
  await expect(dev.getByText(t("members.needManager"))).toHaveCount(2);
  await expect(dev.getByText(t("quota.operatorOnly"))).toBeVisible();
  await expect(dev.getByRole("button", { name: t("members.add") })).toHaveCount(0);
  await expectAccessible(dev, "settings of a Developer");
});

test("service tokens: shown once, replaced and revoked at once", async ({ team }, info) => {
  const t = (k: string, v?: Vars) => msg(langOf(info), k, v);
  const pid = await team.project("team-service");
  const lead = await team.page("lead");
  await lead.goto(`/projects/${pid}/settings`);
  const section = lead.getByRole("region", { name: t("members.serviceTitle") });
  /** Status the server gives a holder of `token` who reads the project. */
  const read = async (token: string) => (await lead.request.get(`/api/v1/projects/${pid}`, { headers: { authorization: `Bearer ${token}` } })).status();
  const shown = section.locator("code.secret");

  await fill(lead, section.getByLabel(t("members.serviceName")), "nightly");
  await press(lead, section.getByRole("button", { name: t("members.createService") }));
  await expect(section.getByRole("alert")).toContainText(t("members.tokenOnce", { name: "nightly" }));
  const first = (await shown.textContent())!;
  expect(first).toMatch(/^clsp_/);
  expect(await read(first)).toBe(200);
  await expectAccessible(lead, "new service token");
  expect(await lead.evaluate(() => JSON.stringify([{ ...localStorage }, { ...sessionStorage }, location.href, document.cookie]))).not.toContain(first);
  await press(lead, section.getByRole("button", { name: t("members.tokenStored") }));
  await expect(shown).toHaveCount(0);
  await lead.reload();
  const row = section.getByRole("row").filter({ hasText: "nightly" });
  await expect(row).toContainText(t("approvals.state.active"));
  await expect(lead.getByText(first)).toHaveCount(0);

  await press(lead, row.getByRole("button", { name: t("members.rotate") }));
  await press(lead, row.getByRole("button", { name: t("members.rotate"), exact: true }));
  await expect(shown).toBeVisible();
  const second = (await shown.textContent())!;
  expect(second).not.toBe(first);
  expect(await read(first)).toBe(401);
  expect(await read(second)).toBe(200);
  await press(lead, section.getByRole("button", { name: t("members.tokenStored") }));

  await press(lead, row.getByRole("button", { name: t("approvals.revoke") }));
  await press(lead, row.getByRole("button", { name: t("approvals.revoke"), exact: true }));
  await expect(row).toContainText(t("approvals.state.revoked"));
  await expect(row.getByRole("button")).toHaveCount(0);
  expect(await read(second)).toBe(401);
  await expectAccessible(lead, "revoked service token");
});

test("audit: who did what, in pages and as an export; closed to a Developer", async ({ team }, info) => {
  const t = (k: string, v?: Vars) => msg(langOf(info), k, v);
  const pid = await team.project("team-audit");
  const mapping = await team.api("dev").mapping(pid, MAPPING);
  const version = await team.api("reviewer").approve(mapping);
  // More events than the screen loads at once.
  for (let i = 0; i < 200; i++) await team.api("lead").call("POST", `/projects/${pid}/members`, { principal: "dev", role: "Developer" });
  await team.api("reviewer").call("POST", `/mapping-versions/${version}/revoke`, { reason: "Wrong unit" });

  const lead = await team.page("lead");
  await lead.goto(`/projects/${pid}/audit`);
  await expect(lead.getByRole("status").filter({ hasText: t("audit.loadedMore", { n: 200, shown: 200 }) })).toBeVisible();
  await fill(lead, lead.getByLabel(t("audit.filter")), "reviewer");
  const rows = lead.locator("tbody tr");
  await expect(rows.filter({ hasText: "mapping.approve" })).toContainText(version);
  await expect(rows.filter({ hasText: "mapping.revoke" })).toHaveCount(0);
  await press(lead, lead.getByRole("button", { name: t("audit.more") }));
  await expect(rows.filter({ hasText: "mapping.revoke" })).toContainText("Wrong unit");
  await expect(lead.getByRole("button", { name: t("audit.more") })).toHaveCount(0);
  await expectAccessible(lead, "audit");

  const download = lead.waitForEvent("download");
  await press(lead, lead.getByRole("button", { name: t("audit.export") }));
  const file = await download;
  expect(file.suggestedFilename()).toBe(`${pid}-audit.ndjson`);
  const events = readFileSync(await file.path(), "utf8").trim().split("\n").map((l) => JSON.parse(l));
  expect(events[0]).toMatchObject({ action: "project.create", principal: "lead", projectId: pid });
  expect(events.filter((e) => e.action === "mapping.revoke")).toMatchObject([{ principal: "reviewer", target: version }]);
  // The export itself is on record.
  await lead.getByLabel(t("audit.filter")).fill("audit.export");
  await expect(rows.first()).toContainText("lead");

  const dev = await team.page("dev");
  await dev.goto(`/projects/${pid}/audit`);
  await expect(dev.getByText(t("audit.needManager"))).toBeVisible();
  await expect(dev.getByRole("button", { name: t("audit.export") })).toHaveCount(0);
  await expectAccessible(dev, "audit closed to a Developer");
});
