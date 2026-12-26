/** Browser tests against the real Silicon Connect service, a fake Silicon Accounts and fixture MCP servers.
 * `pnpm test:e2e` starts them all; it needs Rust and Python 3.11+. E2E_CHANNEL=chrome uses the installed Chrome.
 */
import { randomBytes } from "node:crypto";
import { join } from "node:path";
import { defineConfig } from "@playwright/test";

// One session secret for the whole run: workers inherit it from the main process, so the tests can open the cookie.
const sessionSecret = (process.env.E2E_SESSION_SECRET ||= randomBytes(48).toString("base64"));
const PORT = Number(process.env.E2E_PORT || 4245);
const FIXTURES = Number(process.env.E2E_FIXTURES_PORT || 4250);
const env = {
  APP_ID: "silicon-connect",
  APP_SECRET: "sa_app_connect_fixture_secret_not_real", // tests/e2e/accounts_fake.py
  SILICON_ACCOUNTS_BACKEND_URL: `http://127.0.0.1:${FIXTURES + 3}`,
  SILICON_CONNECT_BACKEND_URL: `http://127.0.0.1:${FIXTURES + 1}`,
  SESSION_SECRET: sessionSecret,
  SILICON_CONNECT_URL: `http://127.0.0.1:${PORT}`,
  REFRESH_STATE_PATH: join(process.cwd(), "test-results/sessions.sqlite"),
};
// The tests open and age sessions with the same settings as the server.
Object.assign(process.env, env, { E2E_BASE_URL: env.SILICON_CONNECT_URL, E2E_PROVIDERS_URL: `http://127.0.0.1:${FIXTURES + 2}` });

export default defineConfig({
  testDir: "./e2e",
  timeout: 60_000,
  expect: { timeout: 15_000 },
  fullyParallel: false,
  workers: 1,
  reporter: [["list"]],
  use: { baseURL: env.SILICON_CONNECT_URL, headless: true, viewport: { width: 1440, height: 900 }, trace: "retain-on-failure", locale: "en-US", timezoneId: "Asia/Kolkata" },
  projects: [{ name: "e2e", use: { browserName: "chromium", channel: process.env.E2E_CHANNEL } }],
  webServer: [
    { command: `python3 ../tests/e2e/serve.py --base ${FIXTURES}`, url: `${env.SILICON_CONNECT_BACKEND_URL}/health`, reuseExistingServer: true, timeout: 600_000, gracefulShutdown: { signal: "SIGTERM", timeout: 10_000 } },
    { command: `./node_modules/.bin/next dev --port ${PORT}`, url: `http://127.0.0.1:${PORT}/robots.txt`, env: { ...env, PORT: String(PORT), NEXT_DIST_DIR: ".next-e2e" }, reuseExistingServer: true, timeout: 180_000 },
  ],
});
