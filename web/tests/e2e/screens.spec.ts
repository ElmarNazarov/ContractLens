// Every screen with recorded API responses (no server needed): axe finds no serious or
// critical violation, results short of a current proof are never green, witnesses keep
// their exact numbers, previews stay text. The responses are shaped like those of
// crates/server (job documents, listings, capabilities); the walkthrough spec runs the
// same screens against a real server (CL-FR-32, CL-NFR-19, CL-T-30).
import { expect, test, type Page } from "@playwright/test";
import { expectAccessible, expectNeverGreen, expectNothingGreen, langOf, msg, press, tabTo } from "./helpers";

const PROFILE = '{"maxVectorItems":8,"timeoutMs":10000,"memoryMb":2048,"maxObligations":200,"totalBudgetMs":120000}';
const page1 = (items: string) => `{"items":[${items}],"nextCursor":null}`;

const IR = `{"kind":"contractlens.schema-ir/v1","name":"erp","format":"openapi","entities":{"Order":{"kind":"record","closed":true,"fields":[
  {"name":"order_id","type":{"kind":"string","maxLen":20},"required":true,"nullable":false,"annotations":{"identity":true},"source":{"pointer":"/components/schemas/Order/properties/order_id","line":11}},
  {"name":"amount","type":{"kind":"decimal","precision":18,"scale":2,"min":"0.10","max":"99999.99"},"required":true,"nullable":false,"source":{"pointer":"/components/schemas/Order/properties/amount","line":13}},
  {"name":"big","type":{"kind":"int","min":-9223372036854775808,"max":9223372036854775807},"required":false,"nullable":true,"source":{"pointer":"/components/schemas/Order/properties/big"}},
  {"name":"status","type":{"kind":"enum","values":["pending","reserved","shipped","cancelled"]},"required":true,"nullable":false,"source":{"pointer":"/components/schemas/Order/properties/status"}},
  {"name":"blob","type":{"kind":"opaque","reason":"oneOf is not modeled"},"required":false,"nullable":false,"source":{"pointer":"/components/schemas/Order/properties/blob"}}
]}},"unsupported":[{"path":"/components/schemas/Order/properties/blob/oneOf","keyword":"oneOf","value":[],"reason":"keyword not modeled; retained"}],"diagnostics":[]}`;

const MAPPING_TEXT = "apiVersion: contractlens.io/v1\nname: order-to-invoice\nsource: erp#Order\ntarget: accounting#Invoice\nmode: preserve_selected\npreserve: [order_id, status]\nmapping:\n  order_ref: {op: field, path: order_id}\n  state: {op: map_enum, value: {op: field, path: status}, cases: {pending: open, reserved: open, shipped: done, cancelled: void}}\n";

const REJECTED = `{"id":"job_r","kind":"verification","state":"succeeded","projectId":"prj_1","input":{"versionId":"ver_1"},"createdAt":3,
 "result":{"verdict":"rejected","report":{"semantics":"cl-sem-1","compiler":"0.1.0","solver":{"name":"z3","version":"4.13.3","mode":"binary"},"profile":${PROFILE},
  "assumptions":["amount has at most 2 fraction digits"],
  "results":[
   {"id":"domain_sat","kind":"domain_sat","status":"PROVED","ms":3},
   {"id":"totality","kind":"totality","status":"PROVED","ms":5,"narrowed":["items has at most 4 entries"]},
   {"id":"collision:status","kind":"collision","status":"COUNTEREXAMPLE","ms":9,"witness":{"inputs":[
     {"order_id":"","amount":0.00,"big":9007199254740993,"status":"pending","note":{"$missing":true}},
     {"order_id":"","amount":0.00,"big":9007199254740993,"status":"reserved","note":null}],
     "observed":{"order_ref":"","state":"open"},"explanation":"status pending and reserved both map to open","validated":true}},
   {"id":"roundtrip_left","kind":"roundtrip_left","status":"UNKNOWN","ms":2,"reason":"uses runtime-only operation regex_match","empirical":{"status":"TESTED_PASS","samples":300}},
   {"id":"target_validity","kind":"target_validity","status":"NOT_APPLICABLE","ms":0}]},
  "repairs":[{"obligation":"collision:status","kind":"preserve","summary":"Declare pending and reserved equivalent","patch":"preserve:\\n  - path: status\\n    equiv: [[pending, reserved]]","weakensContract":true,"requiresReview":true,"requiresRerun":true}]}}`;

const verified = (id: string, extra: string) => `{"id":"${id}","kind":"verification","state":"succeeded","projectId":"prj_1","input":{"versionId":"ver_1"},"createdAt":2,${extra}
 "result":{"verdict":"verified","report":{"semantics":"cl-sem-1","compiler":"0.1.0","solver":{"name":"z3","version":"4.13.3","mode":"binary"},"profile":${PROFILE},
  "results":[{"id":"domain_sat","kind":"domain_sat","status":"PROVED","ms":3},{"id":"collision:status","kind":"collision","status":"PROVED","ms":4}]}}}`;
const STALE = verified("job_s", '"stale":true,"staleReason":"drift check drf_1: schema revision srev_1 -> srev_2 is breaking for this mapping version","staleAt":5,');
const LIMITED = verified("job_l", '"stale":false,"staleReason":null,"gate":{"eligible":false,"reason":"proved with at most 2 list items, below the default 8"},');

const COMPILE = `{"id":"job_c","kind":"compile","state":"succeeded","projectId":"prj_1","input":{"versionId":"ver_1","targets":["typescript","wasm"]},"createdAt":4,
 "result":{"verificationJobId":"job_s","irDigest":"sha256:${"1".repeat(64)}","runtimeDigest":"sha256:${"2".repeat(64)}","differential":{"cases":200,"backend":"wasm+interpreter"},
  "artifacts":[{"path":"ts/index.mjs","target":"typescript","sha256":"${"a".repeat(64)}","size":64},{"path":"wasm/mapping.wasm","target":"wasm","sha256":"${"b".repeat(64)}","size":1000}]}}`;

const ROUTES: Record<string, string> = {
  "/v1/capabilities": `{"statuses":["PROVED","COUNTEREXAMPLE","UNKNOWN","NOT_APPLICABLE","INVALID_DOMAIN"],"empiricalStatuses":["TESTED_PASS","TESTED_FAIL"],"compileTargets":["wasm","python","typescript"],
    "defaultProfile":${PROFILE},"profileCeiling":{"maxVectorItems":64,"timeoutMs":60000,"memoryMb":8192,"maxObligations":1000,"totalBudgetMs":600000},
    "proofFragment":{"certified":["field","map_enum","exact_minor_units"],"runtimeOnly":["regex_match"]}}`,
  "/v1/toolchains": '{"semantics":"cl-sem-1","compiler":"0.1.0","solver":{"name":"z3","version":"4.13.3"}}',
  "/v1/projects": page1('{"id":"prj_1","name":"Demo"}'),
  "/v1/projects/prj_1": '{"id":"prj_1","name":"Demo"}',
  "/v1/projects/prj_1/schemas": page1('{"id":"sch_1","name":"erp","latestRevisionId":"srev_1","latestRevision":1}'),
  "/v1/schemas/sch_1/revisions": page1('{"id":"srev_1","revision":1}'),
  "/v1/schema-revisions/srev_1": `{"id":"srev_1","revision":1,"format":"openapi","ir":${IR},"diagnostics":[{"code":"SCHEMA_OPAQUE","severity":"warning","message":"blob kept opaque","path":"Order.blob","span":{"line":15,"col":9}}]}`,
  "/v1/projects/prj_1/mappings": page1('{"id":"map_1","name":"order-to-invoice","latestRevision":1}'),
  "/v1/mappings/map_1": '{"id":"map_1","name":"order-to-invoice","projectId":"prj_1"}',
  "/v1/mappings/map_1/revisions": page1(`{"id":"mrev_1","revision":1,"text":${JSON.stringify(MAPPING_TEXT)},"ok":true,"diagnostics":[{"code":"TYPE_MAY_BE_MISSING","severity":"warning","message":"order_id may be missing","path":"mapping.order_ref","span":{"line":8,"col":3}}]}`),
  "/v1/mappings/map_1/versions": page1(`{"id":"ver_1","revision":1,"approvedBy":"local","irDigest":"sha256:${"3".repeat(64)}"}`),
  "/v1/mapping-versions/ver_1": `{"id":"ver_1","mappingId":"map_1","revision":1}`,
  "/v1/mapping-versions/ver_1/jobs": page1([
    '{"id":"job_s","kind":"verification","state":"succeeded","verdict":"verified","createdAt":2,"stale":true,"staleReason":"drift","gate":{"eligible":false,"reason":"stale"}}',
    '{"id":"job_l","kind":"verification","state":"succeeded","verdict":"verified","createdAt":3,"stale":false,"staleReason":null,"gate":{"eligible":false,"reason":"narrowed profile"}}',
    '{"id":"job_r","kind":"verification","state":"succeeded","verdict":"rejected","createdAt":4,"stale":false,"staleReason":null,"gate":{"eligible":false,"reason":"rejected"}}',
  ].join(",")),
  "/v1/mapping-versions/ver_1/obligations": `{"mode":"preserve_selected","obligations":["domain_sat","totality","target_validity","collision:order_id","collision:status"],"defaultProfile":${PROFILE}}`,
  "/v1/verification-jobs/job_r": REJECTED,
  "/v1/verification-jobs/job_s": STALE,
  "/v1/verification-jobs/job_l": LIMITED,
  "/v1/verification-jobs/job_c": COMPILE,
};

const PREVIEW = '<img src=x onerror="window.__pwned=1"><script>window.__pwned=2</script>\nexport function map(x) { return x; }\n';

async function mockApi(page: Page) {
  await page.route("**/api/**", async (route) => {
    const url = new URL(route.request().url());
    const path = url.pathname.replace(/^\/api/, "");
    if (path === "/v1/compilation-jobs/job_c/artifacts/0") return route.fulfill({ status: 200, contentType: "application/octet-stream", body: PREVIEW });
    const body = ROUTES[path];
    if (body === undefined) return route.fulfill({ status: 404, contentType: "application/problem+json", body: '{"code":"NOT_FOUND","detail":"not in the recorded fixtures"}' });
    return route.fulfill({ status: 200, contentType: "application/json", body });
  });
}

test.beforeEach(async ({ page }) => { await mockApi(page); });

test("project: schema tree with exact bounds, operated by keyboard", async ({ page }, info) => {
  const lang = langOf(info);
  await page.goto("/projects/prj_1");
  const tree = page.getByRole("tree", { name: msg(lang, "schema.treeLabel", { name: "erp" }) });
  await expect(tree).toContainText(msg(lang, "chip.min", { v: "-9223372036854775808" }));
  await expect(tree).toContainText(msg(lang, "chip.max", { v: "9223372036854775807" }));
  await expect(tree).toContainText(msg(lang, "chip.min", { v: "0.10" }));
  await expect(tree).toContainText(msg(lang, "schema.opaque", { reason: "oneOf is not modeled" }));
  await expect(tree).toContainText(msg(lang, "schema.unsupportedAt", { keyword: "oneOf", reason: "keyword not modeled; retained" }));
  await tabTo(page, tree.getByRole("treeitem").first());
  await page.keyboard.press("ArrowDown");
  await expect(tree.getByRole("treeitem").nth(1)).toBeFocused();
  await page.keyboard.press("End");
  await expect(tree.getByRole("treeitem").last()).toBeFocused();
  await expect(page.getByLabel(msg(lang, "schema.file"), { exact: true })).toHaveAttribute("type", "file");
  await expect(page.getByRole("textbox", { name: msg(lang, "mapping.text") })).toBeVisible();
  await expectAccessible(page, "project");
});

test("mapping: stale, narrowed and rejected results are not green; compile is blocked", async ({ page }, info) => {
  const lang = langOf(info);
  await page.goto("/mappings/map_1");
  const card = page.locator(".version").first();
  await expect(card.getByText(msg(lang, "verdict.stale"))).toHaveClass(/v-stale/);
  await expect(card.getByText(msg(lang, "verdict.notGateEligible"))).toHaveClass(/v-limited/);
  await expect(card.locator(".v-verified")).toHaveCount(0);
  await expect(card.getByRole("note")).toContainText(msg(lang, "mapping.compileBlocked"));
  await press(page, card.locator("summary", { hasText: msg(lang, "plan.title") }));
  await expect(card.getByText("collision:status")).toBeVisible();
  await expect(page.getByRole("textbox", { name: msg(lang, "mapping.text") })).toContainText("order-to-invoice");
  await expectNeverGreen(page);
  await expectAccessible(page, "mapping");
});

test("rejected job: grouped obligations, scope markers, UNKNOWN reason verbatim", async ({ page }, info) => {
  const lang = langOf(info);
  await page.goto("/jobs/job_r");
  await expect(page.locator("p.verdict")).toHaveAttribute("data-verdict", "rejected");
  await expect(page.getByText(msg(lang, "status.PROVED_SCOPED"), { exact: true })).toHaveClass(/badge t-PROVED-scoped/);
  await expect(page.getByText("items has at most 4 entries")).toBeVisible();
  await expect(page.getByText("uses runtime-only operation regex_match")).toBeVisible();
  await expect(page.getByText(msg(lang, "empirical.TESTED_PASS")).first()).toBeVisible();
  const summary = page.getByRole("list", { name: msg(lang, "job.summary") });
  await press(page, summary.getByRole("link").filter({ hasText: msg(lang, "status.COUNTEREXAMPLE") }));
  await expect(page).toHaveURL(/#ob-collision_status$/);
  await expect(page.locator(".strip")).toHaveAttribute("aria-hidden", "true");
  await expect(page.locator(".strip a, .strip button")).toHaveCount(0);
  await expectNeverGreen(page);
  await expectAccessible(page, "rejected job");
});

test("counterexample lab: exact numbers, Missing apart from null, read-only repairs", async ({ page }, info) => {
  const lang = langOf(info);
  await page.goto("/jobs/job_r");
  await press(page, page.getByRole("link", { name: msg(lang, "job.openLab") }));
  await expect(page).toHaveURL(/\/jobs\/job_r\/witness\/collision%3Astatus$/);
  const inputs = page.locator(".witness-table").first();
  await expect(inputs.locator("tr", { hasText: "amount" }).locator("td code")).toHaveText(["0.00", "0.00"]);
  await expect(inputs.locator("tr", { hasText: "big" }).locator("td code")).toHaveText(["9007199254740993", "9007199254740993"]);
  await expect(inputs.locator("tr", { hasText: "note" }).locator(".cell-missing")).toHaveText(msg(lang, "lab.missing"));
  await expect(inputs.locator("tr", { hasText: "note" }).locator(".cell-null")).toHaveText("null");
  await expect(inputs.locator("tr.differs")).toHaveCount(2);
  await expect(page.getByText(msg(lang, "repair.weakens"))).toBeVisible();
  await expect(page.getByRole("button", { name: /apply|применить/i })).toHaveCount(0);
  await expectNeverGreen(page);
  await expectAccessible(page, "counterexample lab");
});

test("stale verified job: never green, re-verify offered", async ({ page }, info) => {
  const lang = langOf(info);
  await page.goto("/jobs/job_s");
  const verdict = page.locator("p.verdict");
  await expect(verdict).toHaveAttribute("data-verdict", "stale");
  await expect(verdict).toHaveText(msg(lang, "verdict.stale"));
  await expect(page.getByText(/drift check drf_1/)).toBeVisible();
  await expect(page.getByRole("button", { name: msg(lang, "job.reverify") })).toBeVisible();
  await expect(page.locator(".v-verified")).toHaveCount(0);
  await expectNeverGreen(page);
  await expectNothingGreen(page);
  await expectAccessible(page, "stale job");
  await page.goto("/jobs/job_l");
  await expect(page.locator("p.verdict")).toHaveAttribute("data-verdict", "not-gate-eligible");
  await expectNeverGreen(page);
});

test("compile job: digests, gating job, preview as text only", async ({ page }, info) => {
  const lang = langOf(info);
  await page.goto("/jobs/job_c");
  await expect(page.getByText("a".repeat(64))).toBeVisible();
  await expect(page.getByRole("link", { name: "job_s" })).toHaveAttribute("href", "/jobs/job_s");
  await expect(page.getByText(msg(lang, "adapter.differentialValue", { cases: 200, backend: "wasm+interpreter" }))).toBeVisible();
  await expect(page.locator("tr", { hasText: "wasm/mapping.wasm" }).getByRole("button", { name: msg(lang, "adapter.preview") })).toHaveCount(0);
  await press(page, page.locator("tr", { hasText: "ts/index.mjs" }).getByRole("button", { name: msg(lang, "adapter.preview") }));
  const pre = page.getByLabel(msg(lang, "adapter.previewOf", { path: "ts/index.mjs" }));
  await expect(pre).toHaveText(PREVIEW);
  expect(await page.evaluate(() => (window as unknown as { __pwned?: number }).__pwned)).toBeUndefined();
  await expect(page.locator("main img")).toHaveCount(0);
  await press(page, page.locator("summary", { hasText: msg(lang, "test.title") }));
  await expect(page.getByRole("note").filter({ hasText: msg(lang, "test.syntheticOnly") })).toBeVisible();
  await expectAccessible(page, "compile job");
});
