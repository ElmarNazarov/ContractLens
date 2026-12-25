// People of the team-mode server that team.setup.ts starts, each with their own token and
// browser. Tokens are generated for one run and reach the tests through the environment.
import { expect, test as base, type Page } from "@playwright/test";
import { langOf, msg } from "./helpers";
import { Api } from "./live";
import { TOKENS_ENV, type Principal } from "./team.env";

function tokenOf(who: Principal): string {
  const tokens = process.env[TOKENS_ENV];
  if (!tokens) throw new Error("no team server: set CONTRACTLENS_SERVER_BIN to a contractlens-server binary");
  return JSON.parse(tokens)[who];
}

interface Team {
  /** REST calls as `who`. */
  api(who: Principal): Api;
  /** A page in a browser of their own, signed in through the token screen. */
  page(who: Principal): Promise<Page>;
  /** A project of `lead` (Owner) with `dev` (Developer), `reviewer` (Reviewer) and the order schemas. */
  project(name: string): Promise<string>;
}

export const test = base.extend<{ team: Team }>({
  team: async ({ browser, request }, use, info) => {
    const lang = langOf(info);
    const contexts: Array<{ close(): Promise<void> }> = [];
    const api = (who: Principal) => new Api(request, tokenOf(who));
    await use({
      api,
      page: async (who) => {
        const token = tokenOf(who);
        const context = await browser.newContext();
        contexts.push(context);
        const page = await context.newPage();
        await page.goto("/settings");
        await page.getByLabel(msg(lang, "settings.token")).fill(token);
        await page.getByRole("button", { name: msg(lang, "settings.save") }).click();
        await expect(page.getByRole("status")).toHaveText(msg(lang, "settings.saved"));
        return page;
      },
      project: async (name) => {
        const lead = api("lead");
        const pid = await lead.project(`${name}-${lang}`);
        await lead.call("POST", `/projects/${pid}/members`, { principal: "dev", role: "Developer" });
        await lead.call("POST", `/projects/${pid}/members`, { principal: "reviewer", role: "Reviewer" });
        await lead.orderSchemas(pid);
        return pid;
      },
    });
    for (const c of contexts) await c.close();
  },
});
