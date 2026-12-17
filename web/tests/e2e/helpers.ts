// Shared steps of the browser tests: keyboard-only focus, axe checks and the "never green"
// rule for results that are not a current proof (CL-FR-32, CL-NFR-19, CL-T-30).
import AxeBuilder from "@axe-core/playwright";
import { expect, type Locator, type Page, type TestInfo } from "@playwright/test";
import { readFileSync } from "node:fs";

const messages: Record<Lang, Record<string, string>> = JSON.parse(readFileSync(new URL("../../lib/messages.json", import.meta.url), "utf8"));

export type Lang = "en" | "ru";

/** The UI language of a Playwright project (its locale picks the catalogue). */
export const langOf = (info: TestInfo): Lang => (String(info.project.use.locale ?? "en").startsWith("ru") ? "ru" : "en");

/** Translated text of a key, with `{name}` placeholders filled. */
export function msg(lang: Lang, key: string, vars: Record<string, string | number> = {}): string {
  const s = messages[lang][key];
  if (s === undefined) throw new Error(`no message ${key}`);
  return s.replace(/\{(\w+)\}/g, (m, k) => (k in vars ? String(vars[k]) : m));
}

/** Press Tab until `target` has focus: proves it is reachable from the keyboard. */
export async function tabTo(page: Page, target: Locator, max = 150): Promise<void> {
  await target.waitFor({ state: "visible", timeout: 60_000 });
  for (let i = 0; i < max; i++) {
    if (await target.evaluate((el) => el === document.activeElement)) return;
    await page.keyboard.press("Tab");
  }
  throw new Error(`not reachable with Tab in ${max} steps: ${target}`);
}

/** Focus `target` by keyboard and activate it with Enter. */
export async function press(page: Page, target: Locator): Promise<void> {
  await tabTo(page, target);
  await page.keyboard.press("Enter");
}

/** Replace the content of a focused text field or editor by typing. */
export async function fill(page: Page, target: Locator, text: string): Promise<void> {
  await tabTo(page, target);
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Delete");
  await page.keyboard.insertText(text);
}

/** No serious or critical axe violations on the current screen. */
export async function expectAccessible(page: Page, screen: string): Promise<void> {
  const r = await new AxeBuilder({ page }).analyze();
  const bad = r.violations
    .filter((v) => v.impact === "serious" || v.impact === "critical")
    .map((v) => `${v.id} (${v.impact}): ${v.help} at ${v.nodes.slice(0, 3).map((n) => n.target.join(" ")).join(" | ")}`);
  expect(bad, `axe on ${screen}`).toEqual([]);
}

/**
 * Results that are not a current proof (UNKNOWN, scoped, stale, not gate-eligible,
 * inconclusive, pending, empirical) never carry the proved colour or class.
 */
export async function expectNeverGreen(page: Page): Promise<void> {
  const offenders = await page.evaluate(() => {
    const probe = document.createElement("span");
    probe.style.color = "var(--proved)";
    document.body.appendChild(probe);
    const green = getComputedStyle(probe).color;
    probe.remove();
    const sel = [
      ".t-UNKNOWN", ".t-PROVED-scoped", ".t-NOT_APPLICABLE", ".v-inconclusive", ".v-stale", ".v-limited", ".v-pending", ".v-failed", ".v-neutral",
      "[data-verdict='stale']", "[data-verdict='inconclusive']", "[data-verdict='not-gate-eligible']", ".panel-empirical", ".scope", "[data-check='notes']",
    ].join(", ");
    return [...document.querySelectorAll<HTMLElement>(sel)]
      .filter((el) => {
        const cs = getComputedStyle(el);
        return el.matches(".v-verified, .t-PROVED, .ok") || cs.color === green || cs.backgroundColor === green || cs.borderLeftColor === green;
      })
      .map((el) => el.outerHTML.slice(0, 160));
  });
  expect(offenders, "results that are not a current proof must not be green").toEqual([]);
}

/** Nothing in the main region is drawn in the proved colour (for stale results). */
export async function expectNothingGreen(page: Page): Promise<void> {
  const offenders = await page.evaluate(() => {
    const probe = document.createElement("span");
    probe.style.color = "var(--proved)";
    document.body.appendChild(probe);
    const green = getComputedStyle(probe).color;
    probe.remove();
    return [...document.querySelectorAll<HTMLElement>("main *")]
      .filter((el) => { const cs = getComputedStyle(el); return cs.color === green || cs.backgroundColor === green; })
      .map((el) => el.outerHTML.slice(0, 160));
  });
  expect(offenders, "a stale result shows nothing in the proved colour").toEqual([]);
}
