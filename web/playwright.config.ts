// Browser tests (CL-FR-32, CL-NFR-19, CL-T-30). `screens` uses recorded API responses and
// needs only the built UI; `walkthrough` and `live` drive a running contractlens-server in
// personal mode through the Next.js proxy (CONTRACTLENS_API_URL, default http://127.0.0.1:8080);
// `team` drives a second server in team mode that tests/e2e/team.setup.ts starts from
// CONTRACTLENS_SERVER_BIN (ports CL_TEAM_API_PORT and CL_TEAM_WEB_PORT, default 8180 and 3100).
// All run in English and Russian. Build first (`pnpm build`); the web server is started
// here unless CL_WEB_URL points at a running UI. CL_E2E_CHANNEL picks an installed browser
// channel (for example msedge) instead of Playwright's bundled Chromium.
import { defineConfig, devices } from "@playwright/test";
import { TEAM_WEB_PORT } from "./tests/e2e/team.env";

const port = Number(process.env.CL_WEB_PORT ?? 3000);
const baseURL = process.env.CL_WEB_URL ?? `http://127.0.0.1:${port}`;
const channel = process.env.CL_E2E_CHANNEL || undefined;
const teamURL = `http://127.0.0.1:${TEAM_WEB_PORT}`;
const browser = { ...devices["Desktop Chrome"], channel };

export default defineConfig({
  testDir: "tests/e2e",
  globalSetup: "./tests/e2e/team.setup.ts",
  timeout: 300_000,
  expect: { timeout: 15_000 },
  fullyParallel: false,
  workers: 1,
  retries: 0,
  forbidOnly: !!process.env.CI,
  reporter: [["list"]],
  use: { baseURL, trace: "retain-on-failure" },
  projects: [
    { name: "screens-en", testMatch: "**/*screens.spec.ts", use: { ...browser, locale: "en-US" } },
    { name: "screens-ru", testMatch: "**/*screens.spec.ts", use: { ...browser, locale: "ru-RU" } },
    { name: "walkthrough-en", testMatch: "walkthrough.spec.ts", use: { ...browser, locale: "en-US" } },
    { name: "walkthrough-ru", testMatch: "walkthrough.spec.ts", use: { ...browser, locale: "ru-RU" } },
    { name: "live-en", testMatch: "live.spec.ts", use: { ...browser, locale: "en-US" } },
    { name: "live-ru", testMatch: "live.spec.ts", use: { ...browser, locale: "ru-RU" } },
    { name: "team-en", testMatch: "team.spec.ts", use: { ...browser, baseURL: teamURL, locale: "en-US" } },
    { name: "team-ru", testMatch: "team.spec.ts", use: { ...browser, baseURL: teamURL, locale: "ru-RU" } },
  ],
  webServer: process.env.CL_WEB_URL
    ? undefined
    : { command: `pnpm exec next start --hostname 127.0.0.1 --port ${port}`, url: baseURL, reuseExistingServer: !process.env.CI, timeout: 120_000 },
});
