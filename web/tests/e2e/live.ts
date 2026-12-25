// Shared by the tests that use a running contractlens-server (walkthrough, live, team): the
// reference examples, and data set up through the REST API behind the UI's /api proxy.
import { readFileSync } from "node:fs";
import { expect, type APIRequestContext, type Page } from "@playwright/test";

type Json = Record<string, any>;

const example = (p: string) => readFileSync(new URL(`../../../examples/${p}`, import.meta.url), "utf8");
export const ERP = example("status-collision/schemas/erp-openapi.yaml");
export const ERP_DRIFTED = ERP.replace("enum: [pending, reserved, shipped, cancelled]", "enum: [pending, reserved, shipped, cancelled, returned]");
export const ACCOUNTING = example("status-collision/schemas/accounting.schema.json");
/** Loses the difference between pending and reserved: verified as rejected. */
export const MAPPING = example("status-collision/mappings/order-to-invoice.yaml");
/** The same mapping with that merge declared as an equivalence, under the same name. */
export const FIXED = example("status-collision/mappings/order-to-invoice.explicit-loss.yaml").replace(/^name: .*$/m, "name: order-to-invoice");
export const HOPS = {
  shop: example("multi-hop/schemas/shop.csv"),
  hub: example("multi-hop/schemas/hub.csv"),
  bi: example("multi-hop/schemas/bi.csv"),
  shopToHub: example("multi-hop/mappings/shop-to-hub.yaml"),
  hubToBi: example("multi-hop/mappings/hub-to-bi.yaml"),
};

/** Longest wait for one verification or compilation. */
export const JOB_TIMEOUT = 180_000;

/** REST calls as one principal; without a token, as the local owner of a personal server. */
export class Api {
  constructor(private readonly request: APIRequestContext, private readonly token?: string) {}

  send(method: string, path: string, data?: unknown) {
    return this.request.fetch(`/api/v1${path}`, { method, data, headers: this.token ? { authorization: `Bearer ${this.token}` } : {} });
  }

  async call(method: string, path: string, data?: unknown): Promise<Json> {
    const r = await this.send(method, path, data);
    expect(r.ok(), `${method} ${path}: ${r.status()} ${r.ok() ? "" : await r.text()}`).toBe(true);
    return r.json();
  }

  /** A new project; the time in its name keeps repeated runs on one server apart. */
  async project(name: string): Promise<string> {
    return (await this.call("POST", "/projects", { name: `${name}-${Date.now()}` })).id;
  }

  async schema(pid: string, name: string, format: string, text: string): Promise<Json> {
    return this.call("POST", `/projects/${pid}/schemas`, { name, format, text });
  }

  /** The two schemas of the status-collision example. */
  async orderSchemas(pid: string): Promise<void> {
    await this.schema(pid, "erp", "openapi", ERP);
    await this.schema(pid, "accounting", "jsonschema", ACCOUNTING);
  }

  /** Id of schema `name` and of its latest revision. */
  async schemaIds(pid: string, name: string): Promise<{ id: string; revision: string }> {
    const s = (await this.call("GET", `/projects/${pid}/schemas?limit=200`)).items.find((x: Json) => x.name === name);
    return { id: s.id, revision: s.latestRevisionId };
  }

  async mapping(pid: string, text: string): Promise<{ id: string; revision: string }> {
    const r = await this.call("POST", `/projects/${pid}/mappings`, { text });
    return { id: r.mapping.id, revision: r.revision.id };
  }

  /** Approve a revision; returns the mapping version. */
  async approve(m: { id: string; revision: string }): Promise<string> {
    return (await this.call("POST", `/mappings/${m.id}/approve`, { revisionId: m.revision })).id;
  }

  /** Wait until a job ends and return it. */
  async job(id: string): Promise<Json> {
    let job: Json = {};
    await expect
      .poll(async () => (job = await this.call("GET", `/verification-jobs/${id}`)).state, { timeout: JOB_TIMEOUT, message: `job ${id} ends` })
      .toMatch(/^(succeeded|failed|cancelled)$/);
    return job;
  }

  /** Verify a mapping version and check the recorded verdict; returns the job id. */
  async verify(version: string, verdict: "verified" | "rejected"): Promise<string> {
    const { id } = await this.call("POST", `/mapping-versions/${version}/verification-jobs`, {});
    expect((await this.job(id)).result?.verdict, `verdict of ${id}`).toBe(verdict);
    return id;
  }
}

/** Data state of a source field in the table of the field graph. */
export const fieldState = (page: Page, table: string, field: string) =>
  page.getByRole("table", { name: table }).locator("tr", { has: page.locator("th code", { hasText: new RegExp(`^${field}$`) }) }).locator("[data-state]");
