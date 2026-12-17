// Keyboard-only walkthrough against a running contractlens-server (personal mode) behind
// the Next.js proxy: create a project, import schemas, write a mapping, approve, verify,
// open the counterexample, fix the mapping, verify, compile, test, export the bundle, then
// drift the source schema and see the proof turn stale. Runs in English and Russian; every
// screen is checked with axe (no serious or critical violations) and for the rule that no
// result short of a current proof is green (CL-FR-32, CL-NFR-19, CL-T-30, CL-NFR-17).
import { readFileSync } from "node:fs";
import { expect, test, type Page } from "@playwright/test";
import { expectAccessible, expectNeverGreen, expectNothingGreen, fill, langOf, msg, press, tabTo, type Lang } from "./helpers";

const read = (p: string) => readFileSync(new URL(`../../../examples/status-collision/${p}`, import.meta.url), "utf8");
const ERP = read("schemas/erp-openapi.yaml");
const ACCOUNTING = read("schemas/accounting.schema.json");
const MAPPING = read("mappings/order-to-invoice.yaml");
// The fixed mapping keeps the name so that it becomes revision 2 of the same mapping.
const FIXED = read("mappings/order-to-invoice.explicit-loss.yaml").replace(/^name: .*$/m, "name: order-to-invoice");
const ERP_DRIFTED = ERP.replace("enum: [pending, reserved, shipped, cancelled]", "enum: [pending, reserved, shipped, cancelled, returned]");

test.describe.configure({ mode: "serial" });

async function importSchema(page: Page, lang: Lang, name: string, format: "o" | "j", text: string) {
  await fill(page, page.getByLabel(msg(lang, "schema.name"), { exact: true }), name);
  const select = page.getByRole("combobox", { name: msg(lang, "schema.format"), exact: true });
  await tabTo(page, select);
  await page.keyboard.press(format);
  await expect(select).toHaveValue(format === "o" ? "openapi" : "jsonschema");
  await fill(page, page.getByLabel(msg(lang, "schema.text"), { exact: true }), text);
  await press(page, page.getByRole("button", { name: msg(lang, "schema.import"), exact: true }));
}

/** Raw JSON number tokens of `field` in the witness inputs, exactly as the server sent them. */
function rawNumbers(body: string, field: string): string[] {
  return [...body.matchAll(new RegExp(`"${field}"\\s*:\\s*(-?\\d+(?:\\.\\d+)?(?:[eE][-+]?\\d+)?)`, "g"))].map((m) => m[1]);
}

test("keyboard-only walkthrough from schemas to a stale proof", async ({ page }, info) => {
  const lang = langOf(info);
  const t = (k: string, v?: Record<string, string | number>) => msg(lang, k, v);

  // Projects: the skip link is the first stop and moves focus to the main region.
  await page.goto("/");
  await expect(page.getByRole("heading", { level: 1, name: t("projects.title") })).toBeVisible();
  await page.keyboard.press("Tab");
  await expect(page.getByRole("link", { name: t("nav.skip") })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.locator("main#main")).toBeFocused();
  await expect(page.getByRole("navigation", { name: t("nav.label") })).toBeVisible();
  await expectAccessible(page, "projects");

  const project = `walkthrough-${lang}-${Date.now()}`;
  await fill(page, page.getByLabel(t("projects.new")), project);
  await press(page, page.getByRole("button", { name: t("projects.create") }));
  await press(page, page.getByRole("link", { name: project }));
  await expect(page).toHaveURL(/\/projects\/[^/]+$/);
  const projectUrl = page.url();
  const projectId = projectUrl.split("/").pop()!;

  // Schemas: import both, then read them in the format viewer.
  await importSchema(page, lang, "erp", "o", ERP);
  await expect(page.getByRole("heading", { level: 3, name: /^erp/ })).toBeVisible();
  await importSchema(page, lang, "accounting", "j", ACCOUNTING);
  await expect(page.getByRole("heading", { level: 3, name: /^accounting/ })).toBeVisible();
  const tree = page.getByRole("tree", { name: t("schema.treeLabel", { name: "erp" }) });
  await expect(tree.getByRole("treeitem").filter({ hasText: "amount" })).toContainText(t("chip.min", { v: "0" }));
  await tabTo(page, tree.getByRole("treeitem").first());
  await page.keyboard.press("ArrowDown");
  await expect(tree.getByRole("treeitem").nth(1)).toBeFocused();
  await expect(page.getByLabel(t("schema.file"), { exact: true })).toHaveAttribute("type", "file");
  await expectAccessible(page, "project with schemas");

  // Mapping: written in the CodeMirror editor; Tab leaves the editor.
  await fill(page, page.getByRole("textbox", { name: t("mapping.text") }), MAPPING);
  await press(page, page.getByRole("button", { name: t("mapping.save"), exact: true }));
  await expect(page).toHaveURL(/\/mappings\/[^/]+$/);
  const mappingUrl = page.url();
  await expect(page.getByRole("heading", { level: 1, name: "order-to-invoice" })).toBeVisible();
  await expectAccessible(page, "mapping");

  // Approve revision 1 and verify it: the status collision is a replayed counterexample.
  await press(page, page.getByRole("button", { name: `${t("mapping.approve")} ${t("schema.revision")} 1` }));
  await press(page, page.locator(".version").first().getByRole("button", { name: t("mapping.verify"), exact: true }));
  await expect(page).toHaveURL(/\/jobs\/[^/]+$/);
  const verdict = page.locator("p.verdict");
  await expect(verdict).toHaveAttribute("data-verdict", "rejected", { timeout: 180_000 });
  const rejectedJob = page.url().split("/").pop()!;
  await expect(page.locator(".v-verified")).toHaveCount(0);
  await expectNeverGreen(page);
  await expectAccessible(page, "rejected verification");

  // Counterexample Lab: exact decimals as the server sent them, Missing apart from null.
  await press(page, page.getByRole("link", { name: t("job.openLab") }).first());
  await expect(page).toHaveURL(/\/witness\//);
  await expect(page.getByRole("heading", { level: 1 })).toContainText("collision:status");
  const raw = await (await page.request.get(`/api/v1/verification-jobs/${rejectedJob}`)).text();
  const amounts = rawNumbers(raw.slice(raw.indexOf('"collision:status"')), "amount");
  expect(amounts.length).toBeGreaterThan(0);
  const shown = await page.locator(".witness-table").first().locator("tr", { has: page.locator("th", { hasText: /^amount$/ }) }).locator("td code").allTextContents();
  expect(shown.length).toBeGreaterThan(0);
  for (const s of shown) expect(amounts).toContain(s);
  await expect(page.locator(".witness-table").first().locator("tr.differs")).toContainText("status");
  await expect(page.getByRole("button", { name: /apply/i })).toHaveCount(0);
  await expectNeverGreen(page);
  await expectAccessible(page, "counterexample lab");

  // Back to the mapping: save the fixed mapping as revision 2, approve and verify it.
  await press(page, page.getByRole("link", { name: t("lab.back") }));
  await press(page, page.getByRole("link", { name: t("job.backToMapping") }));
  await expect(page).toHaveURL(mappingUrl);
  await fill(page, page.getByRole("textbox", { name: t("mapping.text") }), FIXED);
  await press(page, page.getByRole("button", { name: t("mapping.saveRevision") }));
  await press(page, page.getByRole("button", { name: `${t("mapping.approve")} ${t("schema.revision")} 2` }));
  await expect(page.locator(".version")).toHaveCount(2);
  await press(page, page.locator(".version").first().getByRole("button", { name: t("mapping.verify"), exact: true }));
  await expect(page).toHaveURL(/\/jobs\/[^/]+$/);
  await expect(verdict).toHaveAttribute("data-verdict", "verified", { timeout: 180_000 });
  const verifiedJob = page.url();
  await expectNeverGreen(page);
  await expectAccessible(page, "verified verification");

  // Compile the verified version and preview the TypeScript wrapper as text.
  await press(page, page.getByRole("link", { name: t("job.backToMapping") }));
  const card = page.locator(".version").first();
  await expect(card.getByRole("note")).toHaveCount(0);
  await press(page, card.getByRole("button", { name: t("mapping.compile") }));
  await expect(page).toHaveURL(/\/jobs\/[^/]+$/);
  const artifacts = page.getByRole("region", { name: t("job.artifacts") }).or(page.locator("section[aria-labelledby='artifacts']"));
  await expect(artifacts.locator("td > code").filter({ hasText: /^ts\/index\.mjs$/ })).toBeVisible({ timeout: 180_000 });
  await expect(artifacts.getByText(/^sha256:[0-9a-f]{64}/).first()).toBeVisible();
  const row = artifacts.locator("tr", { hasText: "ts/index.mjs" });
  await press(page, row.getByRole("button", { name: t("adapter.preview") }));
  await expect(page.getByLabel(t("adapter.previewOf", { path: "ts/index.mjs" }))).toContainText("export");
  await expect(artifacts.locator("tr", { hasText: "wasm/mapping.wasm" }).getByRole("button", { name: t("adapter.preview") })).toHaveCount(0);
  await expectAccessible(page, "compile result");

  // Synthetic test: labelled empirical, never a proof.
  await press(page, page.getByRole("link", { name: t("job.backToMapping") }));
  const fresh = page.locator(".version").first();
  await press(page, fresh.locator("summary", { hasText: t("test.title") }));
  await expect(fresh.getByRole("note").filter({ hasText: t("test.syntheticOnly") })).toBeVisible();
  await fill(page, fresh.getByLabel(t("test.fixtures")), '[{"name": "pending order", "input": {"order_id": "007", "currency": "EUR", "amount": 12.34, "status": "pending"}, "expect": {"order_ref": "007", "currency": "EUR", "total_cents": 1234, "state": "open"}}]');
  await fill(page, fresh.getByLabel(new RegExp(t("test.samples"))), "50");
  await press(page, fresh.getByRole("button", { name: t("test.run") }));
  const report = fresh.getByTestId("test-report");
  await expect(report).toContainText(t("test.empirical"), { timeout: 120_000 });
  await expectNeverGreen(page);

  // Evidence bundle download.
  const download = page.waitForEvent("download");
  await press(page, fresh.getByRole("button", { name: t("mapping.bundle") }));
  expect((await download).suggestedFilename()).toMatch(/\.clbundle\.zip$/);
  await expectAccessible(page, "mapping with versions");

  // Drift: a new ERP revision adds a status; the drift check makes the proof stale.
  await page.goto(projectUrl);
  await importSchema(page, lang, "erp", "o", ERP_DRIFTED);
  const schemas = await (await page.request.get(`/api/v1/projects/${projectId}/schemas?limit=200`)).json();
  const erp = schemas.items.find((s: { name: string }) => s.name === "erp");
  const revs = (await (await page.request.get(`/api/v1/schemas/${erp.id}/revisions?limit=200`)).json()).items;
  expect(revs.length).toBe(2);
  const drift = await page.request.post(`/api/v1/projects/${projectId}/drift-checks`, { data: { fromRevisionId: revs[0].id, toRevisionId: revs[1].id } });
  expect(drift.status()).toBe(201);
  await page.goto(verifiedJob);
  await expect(verdict).toHaveAttribute("data-verdict", "stale");
  await expect(verdict).toContainText(t("verdict.stale"));
  await expect(page.locator(".v-verified")).toHaveCount(0);
  await expect(page.getByRole("button", { name: t("job.reverify") })).toBeVisible();
  await expectNeverGreen(page);
  await expectNothingGreen(page);
  await expectAccessible(page, "stale verification");
});
