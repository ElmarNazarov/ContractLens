// Analysis screens (drift, compositions, field graph) over responses recorded from
// contractlens-server in personal mode (fixtures/flow.json: the multi-hop and
// status-collision examples, before and after a drift check; ids are shortened). Each screen
// is checked with axe, in light and dark, and for the rule that only a current proof is
// green (CL-FR-25, CL-FR-26, CL-FR-32, CL-NFR-17, CL-NFR-19).
import { readFileSync } from "node:fs";
import { expect, test, type Page } from "@playwright/test";
import { expectAccessible, expectNeverGreen, expectNothingGreen, langOf, msg, press, tabTo } from "./helpers";

type Bodies = Record<string, string>;
const recorded: { before: Bodies; after: Bodies } = JSON.parse(readFileSync(new URL("./fixtures/flow.json", import.meta.url), "utf8"));
const before = recorded.before;
const after = { ...recorded.before, ...recorded.after };

/** Serve recorded bodies; `posts` answers creations and records what was sent. */
async function serve(page: Page, bodies: Bodies, posts: Bodies = {}) {
  const sent: Array<{ path: string; body: unknown }> = [];
  await page.route("**/api/**", async (route) => {
    const req = route.request();
    const path = new URL(req.url()).pathname.replace(/^\/api/, "");
    const post = req.method() === "POST";
    if (post) sent.push({ path, body: req.postDataJSON() });
    const body = post ? posts[path] : bodies[path];
    if (body === undefined) return route.fulfill({ status: 404, contentType: "application/problem+json", body: '{"code":"NOT_FOUND","detail":"not in the recorded fixtures"}' });
    return route.fulfill({ status: post ? 201 : 200, contentType: "application/json", body });
  });
  return sent;
}

/** axe in both colour schemes, no sideways scrolling on a phone, and an optional screenshot. */
async function expectScreen(page: Page, name: string, lang: string) {
  const size = page.viewportSize()!;
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme });
    await expectAccessible(page, `${name} (${colorScheme})`);
    if (process.env.CL_SCREENSHOTS) await page.screenshot({ path: `${process.env.CL_SCREENSHOTS}/${name}-${lang}-${colorScheme}.png`, fullPage: true });
  }
  await page.emulateMedia({ colorScheme: "light" });
  await page.setViewportSize({ width: 375, height: 740 });
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  expect(overflow, `${name} scrolls sideways at 375 px`).toBeLessThanOrEqual(0);
  await expectAccessible(page, `${name} (375 px)`);
  if (process.env.CL_SCREENSHOTS) await page.screenshot({ path: `${process.env.CL_SCREENSHOTS}/${name}-${lang}-phone.png`, fullPage: true });
  await page.setViewportSize(size);
}

const recent = (bodies: Bodies, path: string) => JSON.parse(bodies[path]);

test("project: drift and compositions are reachable from the keyboard", async ({ page }, info) => {
  const lang = langOf(info);
  await serve(page, after);
  await page.goto("/projects/prj_1");
  await press(page, page.getByRole("link", { name: msg(lang, "drift.link") }));
  await expect(page).toHaveURL(/\/projects\/prj_1\/drift$/);
  await page.goBack();
  await press(page, page.getByRole("link", { name: msg(lang, "compose.link") }));
  await expect(page).toHaveURL(/\/projects\/prj_1\/compositions$/);
});

test("drift: compare two revisions, read the changes and the stale proof", async ({ page }, info) => {
  const lang = langOf(info);
  const t = (k: string, v?: Record<string, string | number>) => msg(lang, k, v);
  const path = "/v1/projects/prj_1/drift-checks";
  const sent = await serve(page, after, { [path]: after["/v1/drift-checks/drf_1/results"] });
  await page.goto("/projects/prj_1/drift");
  await expect(page.getByRole("combobox", { name: t("drift.schema") })).toContainText("erp");
  await expect(page.getByRole("link", { name: t("drift.pair", { schema: "erp", from: 1, to: 2 }) })).toBeVisible();
  // The same revision on both sides cannot be compared.
  const to = page.getByRole("combobox", { name: t("drift.to") });
  await to.selectOption("srev_erp_1");
  await expect(page.getByText(t("drift.sameRevision"))).toBeVisible();
  await expect(page.getByRole("button", { name: t("drift.run") })).toBeDisabled();
  await to.selectOption("srev_erp_2");
  await expectScreen(page, "drift-list", lang);
  await press(page, page.getByRole("button", { name: t("drift.run") }));
  await expect(page).toHaveURL(/\/drift\/drf_1$/);
  expect(sent).toEqual([{ path, body: { fromRevisionId: "srev_erp_1", toRevisionId: "srev_erp_2" } }]);

  const changes = page.getByRole("table", { name: t("drift.changes") });
  const rows = changes.getByRole("row");
  await expect(rows.nth(1)).toContainText("note");
  await expect(rows.nth(1)).toContainText(t("drift.impact.breaking"));
  await expect(changes).toContainText("0.1");
  await expect(changes).toContainText('["returned"]');
  const affected = page.getByRole("region", { name: new RegExp("order-to-invoice") });
  await expect(affected.getByRole("heading", { level: 3 })).toContainText(t("drift.status.breaking"));
  await expect(affected.getByRole("link", { name: t("drift.staleJob", { id: "job_invoice" }) })).toHaveAttribute("href", "/jobs/job_invoice");
  await expect(affected.getByText(t("verdict.stale"))).toHaveClass(/v-stale/);
  await expect(affected.getByRole("table")).toContainText("collision:status");
  await expectNeverGreen(page);
  await expectNothingGreen(page);
  await expectScreen(page, "drift-result", lang);
});

test("drift: long results are paged and filtered by severity", async ({ page }, info) => {
  const lang = langOf(info);
  const check = recent(after, "/v1/drift-checks/drf_1/results");
  check.diff.changes = Array.from({ length: 60 }, (_, i) => ({ entity: "Order", path: `field_${i}`, kind: "range_changed", impact: i % 2 ? "neutral" : "narrowing", before: { max: i }, after: { max: i + 1 } }));
  await serve(page, { ...after, "/v1/drift-checks/drf_1/results": JSON.stringify(check) });
  await page.goto("/drift/drf_1");
  const table = page.getByRole("table", { name: msg(lang, "drift.changes") });
  await expect(table.getByRole("row")).toHaveCount(26);
  const pager = page.getByRole("group", { name: msg(lang, "drift.pageOf", { label: msg(lang, "drift.changes") }) });
  await press(page, pager.getByRole("button", { name: msg(lang, "drift.pageNext") }));
  await expect(pager).toContainText(msg(lang, "drift.page", { page: 2, pages: 3, n: 60 }));
  await page.getByRole("combobox", { name: msg(lang, "drift.filter") }).selectOption("neutral");
  await expect(pager).toContainText(msg(lang, "drift.page", { page: 1, pages: 2, n: 30 }));
  await expect(table.getByText(msg(lang, "drift.impact.narrowing"))).toHaveCount(0);
});

test("composition: build a chain from the keyboard and see the hop that loses information", async ({ page }, info) => {
  const lang = langOf(info);
  const t = (k: string, v?: Record<string, string | number>) => msg(lang, k, v);
  const path = "/v1/projects/prj_1/compositions";
  const sent = await serve(page, before, { [path]: `{"composition":${before["/v1/compositions/cmp_1"]},"job":${before["/v1/verification-jobs/job_chain"]}}` });
  await page.goto("/projects/prj_1/compositions");
  await tabTo(page, page.getByLabel(t("compose.name")));
  await page.keyboard.type("shop-to-bi");
  const hop = (n: number) => page.getByRole("combobox", { name: t("compose.hop", { n }), exact: true });
  await hop(1).selectOption("mver_bi");
  await hop(2).selectOption("mver_hub");
  await expect(page.getByRole("note")).toContainText(t("compose.gap", { n: 2, prev: 1 }));
  await press(page, page.getByRole("button", { name: t("compose.up", { n: 2 }) }));
  await expect(hop(1)).toBeFocused();
  await expect(hop(1)).toHaveValue("mver_hub");
  await expect(page.getByRole("note")).toHaveCount(0);
  await expectScreen(page, "compositions", lang);
  await press(page, page.getByRole("button", { name: t("compose.run") }));
  await expect(page).toHaveURL(/\/compositions\/cmp_1$/);
  expect(sent).toEqual([{ path, body: { name: "shop-to-bi", stages: ["mver_hub", "mver_bi"] } }]);

  await expect(page.locator("p.verdict")).toHaveAttribute("data-verdict", "rejected");
  await expect(page.getByRole("heading", { name: t("compose.lossAt", { path: "channel", hop: 2, total: 2, mapping: "hub-to-bi" }) })).toBeVisible();
  const hops = page.getByRole("list", { name: t("compose.chain") }).getByRole("listitem");
  await expect(hops.nth(1)).toContainText(t("compose.losesHere", { paths: "channel" }));
  await expect(hops.nth(0)).not.toContainText(t("compose.losesHere", { paths: "channel" }));
  await expect(page.getByText(t("compose.lossNone"))).toHaveCount(0);
  await expect(page.getByRole("link", { name: t("compose.openWitness", { id: "collision:channel" }) })).toHaveAttribute("href", "/jobs/job_chain/witness/collision%3Achannel");
  await expectNeverGreen(page);
  await expectScreen(page, "composition", lang);
});

test("composition: a stale or undecided result never says that nothing is lost", async ({ page }, info) => {
  const lang = langOf(info);
  const job = recent(before, "/v1/verification-jobs/job_chain");
  job.result.verdict = "verified";
  for (const r of job.result.report.results) { r.status = "PROVED"; delete r.witness; }
  const at = "/v1/verification-jobs/job_chain";
  const none = page.getByText(msg(lang, "compose.lossNone"));
  const open = async (over: object) => {
    await page.unrouteAll();
    await serve(page, { ...before, [at]: JSON.stringify({ ...job, ...over }) });
    await page.goto("/compositions/cmp_1");
  };
  await open({ stale: false, staleReason: null, gate: { eligible: true, reason: null } });
  await expect(none).toBeVisible();
  await open({ stale: true, staleReason: "drift check drf_1", gate: { eligible: false, reason: "stale" } });
  await expect(page.locator("p.verdict")).toHaveAttribute("data-verdict", "stale");
  await expect(page.getByRole("button", { name: msg(lang, "compose.again") })).toBeVisible();
  await expect(none).toHaveCount(0);
  await expectNothingGreen(page);
  await expectAccessible(page, "stale composition");
  job.result.verdict = "inconclusive";
  job.result.report.results.find((r: { id: string }) => r.id === "collision:channel").status = "UNKNOWN";
  await open({ stale: false, staleReason: null });
  await expect(page.getByText(msg(lang, "compose.lossUndecided"))).toBeVisible();
  await expect(none).toHaveCount(0);
  await expectNeverGreen(page);
});

test("field graph: states, keyboard selection, the same data in the table", async ({ page }, info) => {
  const lang = langOf(info);
  const t = (k: string, v?: Record<string, string | number>) => msg(lang, k, v);
  await serve(page, before);
  await page.goto("/mappings/map_invoice");
  await press(page, page.locator(".version").getByRole("link", { name: t("graph.link") }));
  await expect(page).toHaveURL(/\/versions\/mver_invoice\/graph$/);
  const table = page.getByRole("table", { name: t("graph.sourceTable") });
  const state = (field: string) => table.locator("tr", { has: page.locator("th code", { hasText: new RegExp(`^${field}$`) }) }).locator("[data-state]");
  await expect(state("order_id")).toHaveAttribute("data-state", "preserved");
  await expect(state("status")).toHaveAttribute("data-state", "lossy");
  await expect(state("amount")).toHaveAttribute("data-state", "used");
  await expect(state("note")).toHaveAttribute("data-state", "unmapped");
  await expect(table.getByRole("link", { name: t("graph.openWitness", { id: "collision:status" }) })).toHaveAttribute("href", "/jobs/job_invoice/witness/collision%3Astatus");
  const picture = page.getByRole("group", { name: t("graph.groupLabel") });
  const amount = picture.getByRole("button", { name: /^amount/ });
  await press(page, amount);
  await expect(amount).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByRole("status", { name: t("graph.details") })).toContainText(t("graph.via", { ops: "exact_minor_units" }));
  await expect(picture.getByRole("button", { name: /^total_cents/ })).toHaveClass(/linked/);
  expect(await page.evaluate(() => getComputedStyle(document.activeElement!).outlineStyle)).toBe("solid");
  await press(page, page.getByRole("link", { name: t("graph.skip") }));
  await expect(page).toHaveURL(/#graph-table$/);
  await page.getByRole("combobox", { name: t("graph.filter") }).selectOption("lossy");
  await expect(table.getByRole("row")).toHaveCount(2);
  await page.getByRole("combobox", { name: t("graph.filter") }).selectOption("");
  await expectNeverGreen(page);
  await expectScreen(page, "graph", lang);
});

test("field graph: after a drift check nothing is shown as preserved", async ({ page }, info) => {
  const lang = langOf(info);
  await serve(page, after);
  await page.goto("/versions/mver_invoice/graph");
  await expect(page.getByText(msg(lang, "graph.staleJob"))).toBeVisible();
  await expect(page.locator("[data-state='preserved'], .g-preserved")).toHaveCount(0);
  await expect(page.getByText(msg(lang, "graph.whyStale")).first()).toBeVisible();
  await expectNothingGreen(page);
  await expectScreen(page, "graph-stale", lang);
});
