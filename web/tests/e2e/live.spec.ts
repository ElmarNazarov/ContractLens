// Analysis and governance screens against a running contractlens-server in personal mode, in
// English and Russian. Every answer comes from the server: data is set up through the REST API
// in a project of its own per test, and the assertions are what a person reads on the screen
// (CL-FR-25, CL-FR-26, CL-FR-32, CL-NFR-17, CL-NFR-19, CL-T-30).
import { expect, test } from "@playwright/test";
import { expectAccessible, expectNeverGreen, expectNothingGreen, fill, langOf, msg, press } from "./helpers";
import { Api, ERP_DRIFTED, fieldState, FIXED, HOPS, JOB_TIMEOUT, MAPPING } from "./live";

type Vars = Record<string, string | number>;

test("drift: a new schema revision makes the proof stale", async ({ page, request }, info) => {
  const lang = langOf(info);
  const t = (k: string, v?: Vars) => msg(lang, k, v);
  const api = new Api(request);
  const pid = await api.project(`live-drift-${lang}`);
  await api.orderSchemas(pid);
  const version = await api.approve(await api.mapping(pid, FIXED));
  const job = await api.verify(version, "verified");

  // With one revision there is nothing to compare.
  await page.goto(`/projects/${pid}`);
  await press(page, page.getByRole("link", { name: t("drift.link") }));
  await expect(page.getByText(t("drift.noPair"))).toBeVisible();
  await expect(page.getByText(t("drift.empty"))).toBeVisible();
  const erp = await api.schemaIds(pid, "erp");
  await api.call("POST", `/schemas/${erp.id}/revisions`, { format: "openapi", text: ERP_DRIFTED });

  await page.reload();
  await expect(page.getByRole("combobox", { name: t("drift.schema") })).toContainText("erp");
  await expectAccessible(page, "drift checks");
  await press(page, page.getByRole("button", { name: t("drift.run") }));
  await expect(page).toHaveURL(/\/drift\/drf_[^/]+$/);
  await expect(page.getByText(t("drift.pair", { schema: "erp", from: 1, to: 2 }))).toBeVisible();
  const change = page.getByRole("table", { name: t("drift.changes") }).getByRole("row").nth(1);
  await expect(change).toContainText("status");
  await expect(change).toContainText(t("drift.kind.enum_values_added"));
  await expect(change).toContainText('["returned"]');
  const affected = page.getByRole("region", { name: /order-to-invoice/ });
  await expect(affected.getByRole("heading", { level: 3 })).toContainText(t("drift.status.breaking"));
  await expect(affected.getByRole("table")).toContainText("collision:status");
  await expect(affected.getByText(t("verdict.stale"))).toHaveClass(/v-stale/);
  await expectNeverGreen(page);
  await expectNothingGreen(page);
  await expectAccessible(page, "drift result");

  await press(page, affected.getByRole("link", { name: t("drift.staleJob", { id: job }) }));
  await expect(page.locator("p.verdict")).toHaveAttribute("data-verdict", "stale");
  await expect(page.getByText(t("job.recorded", { verdict: t("verdict.verified") }))).toBeVisible();
  await expect(page.getByText(/drift check drf_/)).toBeVisible();

  await page.goto(`/versions/${version}/graph`);
  await expect(page.getByText(t("graph.staleJob"))).toBeVisible();
  await expect(fieldState(page, t("graph.sourceTable"), "order_id")).toHaveAttribute("data-state", "unproved");
  await expect(page.locator("[data-state='preserved'], [data-state='equivalent']")).toHaveCount(0);
  await expectNothingGreen(page);
  await expectAccessible(page, "stale field graph");

  await page.goto(`/projects/${pid}/drift`);
  await expect(page.getByRole("listitem").filter({ hasText: t("drift.pair", { schema: "erp", from: 1, to: 2 }) })).toContainText(t("drift.listAffected", { n: 1, breaking: 1 }));
});

/** The multi-hop example with both mappings approved. */
async function chain(api: Api, name: string) {
  const pid = await api.project(name);
  for (const s of ["shop", "hub", "bi"] as const) await api.schema(pid, s, "csv", HOPS[s]);
  return { pid, shopToHub: await api.approve(await api.mapping(pid, HOPS.shopToHub)), hubToBi: await api.approve(await api.mapping(pid, HOPS.hubToBi)) };
}

test("composition: two mappings that are fine alone lose a field together", async ({ page, request }, info) => {
  const lang = langOf(info);
  const t = (k: string, v?: Vars) => msg(lang, k, v);
  const api = new Api(request);
  const { pid, shopToHub, hubToBi } = await chain(api, `live-chain-${lang}`);
  await api.verify(shopToHub, "verified");
  await api.verify(hubToBi, "verified");

  await page.goto(`/projects/${pid}`);
  await press(page, page.getByRole("link", { name: t("compose.link") }));
  await fill(page, page.getByLabel(t("compose.name")), "shop-to-bi");
  const hop = (n: number) => page.getByRole("combobox", { name: t("compose.hop", { n }), exact: true });
  await hop(1).selectOption(hubToBi);
  await hop(2).selectOption(shopToHub);
  await expect(page.getByRole("note")).toContainText(t("compose.gap", { n: 2, prev: 1 }));
  await press(page, page.getByRole("button", { name: t("compose.up", { n: 2 }) }));
  await expect(page.getByRole("note")).toHaveCount(0);
  await expectAccessible(page, "compositions");
  await press(page, page.getByRole("button", { name: t("compose.run") }));
  await expect(page).toHaveURL(/\/compositions\/cmp_[^/]+$/);

  await expect(page.locator("p.verdict")).toHaveAttribute("data-verdict", "rejected", { timeout: JOB_TIMEOUT });
  await expect(page.getByRole("heading", { name: t("compose.lossAt", { path: "channel", hop: 2, total: 2, mapping: "hub-to-bi" }) })).toBeVisible();
  const hops = page.getByRole("list", { name: t("compose.chain") }).getByRole("listitem");
  await expect(hops.nth(1)).toContainText(t("compose.losesHere", { paths: "channel" }));
  await expect(hops.nth(0)).toContainText("shop-to-hub");
  await expect(hops.nth(0)).not.toContainText(t("compose.losesHere", { paths: "channel" }));
  await expect(page.getByText(t("compose.lossNone"))).toHaveCount(0);
  await expectNeverGreen(page);
  await expectAccessible(page, "composition that loses a field");

  await press(page, page.getByRole("link", { name: t("compose.openWitness", { id: "collision:channel" }) }));
  await expect(page.getByRole("heading", { level: 1 })).toContainText("collision:channel");
  await expect(page.locator(".witness-table").first().locator("tr.differs")).toContainText("channel");
  await expectAccessible(page, "counterexample of a composition");
});

test("composition: a proved chain turns stale, and a revoked hop is refused", async ({ page, request }, info) => {
  const lang = langOf(info);
  const t = (k: string, v?: Vars) => msg(lang, k, v);
  const api = new Api(request);
  const { pid, shopToHub } = await chain(api, `live-proved-chain-${lang}`);
  // A second hop that keeps everything the first one promises.
  const keep = await api.approve(await api.mapping(pid, "apiVersion: contractlens.io/v1\nname: hub-copy\nsource: hub#Row\ntarget: hub#Row\nmode: preserve_selected\npreserve: [order_id, channel, amount_cents]\nmapping:\n  order_id: {op: field, path: order_id}\n  channel: {op: field, path: channel}\n  amount_cents: {op: field, path: amount_cents}\n"));
  const { composition } = await api.call("POST", `/projects/${pid}/compositions`, { name: "shop-to-copy", stages: [shopToHub, keep] });
  await page.goto(`/compositions/${composition.id}`);
  const verdict = page.locator("p.verdict");
  await expect(verdict).toHaveAttribute("data-verdict", "verified", { timeout: JOB_TIMEOUT });
  await expect(page.getByText(t("compose.lossNone"))).toBeVisible();
  await expectNeverGreen(page);
  await expectAccessible(page, "proved composition");

  const shop = await api.schemaIds(pid, "shop");
  const next = await api.call("POST", `/schemas/${shop.id}/revisions`, { format: "csv", text: HOPS.shop.replace("web|app|store", "web|app|store|phone") });
  await api.call("POST", `/projects/${pid}/drift-checks`, { fromRevisionId: shop.revision, toRevisionId: next.id });
  await page.reload();
  await expect(verdict).toHaveAttribute("data-verdict", "stale");
  await expect(page.getByText(t("compose.lossStale"))).toBeVisible();
  await expect(page.getByText(t("compose.lossNone"))).toHaveCount(0);
  await expectNothingGreen(page);
  await expectAccessible(page, "stale composition");

  // The approval is revoked while the page is open: the server refuses the new run.
  await api.call("POST", `/mapping-versions/${keep}/revoke`, { reason: "superseded" });
  await press(page, page.getByRole("button", { name: t("compose.again") }));
  await expect(page.getByRole("alert").filter({ hasText: "was revoked" })).toContainText(t("error.APPROVAL_REQUIRED"));
  await page.goto(`/projects/${pid}/compositions`);
  await expect(page.getByRole("listitem").filter({ hasText: "shop-to-copy" })).toContainText(t("verdict.stale"));
  const option = page.getByRole("combobox", { name: t("compose.hop", { n: 1 }), exact: true }).locator(`option[value="${keep}"]`);
  await expect(option).toHaveText(t("compose.optionRevoked", { mapping: "hub-copy", n: 1 }));
  await expect(option).toBeDisabled();
});

test("field graph: a rejected and a verified mapping", async ({ page, request }, info) => {
  const lang = langOf(info);
  const t = (k: string, v?: Vars) => msg(lang, k, v);
  const api = new Api(request);
  const pid = await api.project(`live-graph-${lang}`);
  await api.orderSchemas(pid);
  const mapping = await api.mapping(pid, MAPPING);
  const lossy = await api.approve(mapping);
  const state = (field: string) => fieldState(page, t("graph.sourceTable"), field);

  // Before any verification nothing is preserved.
  await page.goto(`/mappings/${mapping.id}`);
  await press(page, page.locator(".version").getByRole("link", { name: t("graph.link") }));
  await expect(page.getByText(t("graph.noJob"))).toBeVisible();
  await expect(state("order_id")).toHaveAttribute("data-state", "unproved");
  await expectNothingGreen(page);

  const rejected = await api.verify(lossy, "rejected");
  await page.reload();
  await expect(state("order_id")).toHaveAttribute("data-state", "preserved");
  await expect(state("status")).toHaveAttribute("data-state", "lossy");
  await expect(state("amount")).toHaveAttribute("data-state", "used");
  await expect(page.getByRole("link", { name: rejected })).toBeVisible();
  const picture = page.getByRole("group", { name: t("graph.groupLabel") });
  await press(page, picture.getByRole("button", { name: /^status/ }));
  const details = page.getByRole("status", { name: t("graph.details") });
  await expect(details).toContainText(t("graph.via", { ops: "map_enum" }));
  await expect(details).toContainText(t("graph.state.lossy"));
  await expect(picture.getByRole("button", { name: /^state/ })).toHaveClass(/linked/);
  await expectNeverGreen(page);
  await expectAccessible(page, "field graph of a rejected mapping");
  await press(page, details.getByRole("link", { name: t("graph.openWitness", { id: "collision:status" }) }));
  await expect(page.locator(".witness-table").first().locator("tr.differs")).toContainText("status");

  const fixed = await api.call("POST", `/mappings/${mapping.id}/revisions`, { text: FIXED });
  const verified = await api.approve({ id: mapping.id, revision: fixed.id });
  await api.verify(verified, "verified");
  await page.goto(`/versions/${verified}/graph`);
  await expect(state("order_id")).toHaveAttribute("data-state", "preserved");
  // The declared merge is not hidden behind a plain "preserved".
  await expect(state("status")).toHaveAttribute("data-state", "equivalent");
  await expect(page.locator("[data-state='lossy']")).toHaveCount(0);
  await expect(page.getByText(t("verdict.verified"), { exact: true })).toHaveClass(/v-verified/);
  await expectNeverGreen(page);
  await expectAccessible(page, "field graph of a verified mapping");
});

test("governance on a personal server: the local owner decides alone, and it is recorded", async ({ page, request }, info) => {
  const lang = langOf(info);
  const t = (k: string, v?: Vars) => msg(lang, k, v);
  const api = new Api(request);
  const pid = await api.project(`live-owner-${lang}`);
  await api.orderSchemas(pid);
  const mapping = await api.mapping(pid, MAPPING);
  await api.approve(mapping);

  await page.goto(`/mappings/${mapping.id}/contract`);
  await page.getByLabel(t("policy.preserveField", { path: "status" })).uncheck();
  await expect(page.locator("[data-weakens='1']")).toContainText(t("policy.weakensCount", { n: 1 }));
  await press(page, page.getByRole("button", { name: t("mapping.saveRevision") }));
  await expect(page.getByText(t("policy.savedAs", { n: 2 }))).toBeVisible();
  await fill(page, page.getByLabel(t("approvals.requestReason")), "The status is not used downstream");
  await press(page, page.getByRole("button", { name: t("approvals.sendLoss") }));
  await expect(page).toHaveURL(/\/approvals\/apreq_[^/]+$/);
  await press(page, page.getByRole("button", { name: t("approvals.approve"), exact: true }));
  await expect(page.getByText(t("approvals.useLoss"))).toBeVisible();
  await expectAccessible(page, "accepted weakening");
  await press(page, page.getByRole("button", { name: t("mapping.approve") }));
  await expect(page.getByText(t("approvals.revisionApproved"))).toBeVisible();

  // That owner also operates the server, so the limits of the project can be changed here.
  await page.goto(`/projects/${pid}/settings`);
  const quota = page.getByRole("region", { name: t("quota.title") });
  await fill(page, quota.getByLabel(t("quota.maxQueuedJobs")), "7");
  await press(page, quota.getByRole("button", { name: t("quota.save") }));
  await expect(quota.getByText(t("quota.saved"))).toBeVisible();
  await expect(quota.getByRole("definition").first()).toHaveText("7");
  await expectAccessible(page, "settings on a personal server");

  await page.goto(`/projects/${pid}/audit`);
  const row = page.getByRole("row").filter({ hasText: "approval.approve" });
  await expect(row).toContainText("local");
  await expectAccessible(page, "audit on a personal server");
});
