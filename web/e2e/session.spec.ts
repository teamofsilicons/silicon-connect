/** The shell around the workspace, the session keeper and signing out. */
import { expect, test, type BrowserContext, type Page } from "@playwright/test";
import { account, appConfig, BASE, sessionOf, signedIn, watchErrors } from "./support";

test.describe.configure({ mode: "serial" });

let context: BrowserContext;
let page: Page;
let me = "";
let errors: string[] = [];

test.beforeAll(async ({ browser }) => {
  const who = await account("carbon", "shell");
  me = who.id;
  context = await signedIn(browser, who);
  page = await context.newPage();
  errors = watchErrors(page);
});

test.afterAll(async () => {
  await context?.close();
});

test("the shell: the app's sections, the account menu and the ⌘K palette", async () => {
  await page.goto(appConfig.home);
  const nav = page.getByRole("navigation", { name: "Main", exact: true });
  await expect(nav).toBeVisible();
  const items = appConfig.nav.filter(item => !item.reviewer);
  for (const item of items) await expect(nav.getByRole("link", { name: item.label })).toHaveAttribute("href", item.href);
  await expect(nav.getByRole("link", { name: appConfig.nav[0]!.label })).toHaveAttribute("aria-current", "page");

  await page.getByRole("button", { name: /^Account/ }).click();
  const menu = page.getByRole("dialog", { name: /^Account/ });
  await expect(menu).toContainText(me);
  await expect(menu).toContainText("Carbon");
  await expect(menu.getByRole("link", { name: "Your account" })).toBeVisible();
  await page.keyboard.press("Escape");

  const target = items[items.length - 1]!;
  await page.keyboard.press(process.platform === "darwin" ? "Meta+K" : "Control+K");
  await expect(page.getByPlaceholder("Where to?")).toBeVisible();
  await page.keyboard.type(target.label);
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(new RegExp(`${target.href}$`));
  await expect(nav.getByRole("link", { name: target.label })).toHaveAttribute("aria-current", "page");
});

test("the session keeper's refresh does nothing while the token has time left", async () => {
  const before = await sessionOf(context);
  const response = await page.request.post("/auth/refresh", { headers: { Origin: BASE } });
  expect(response.status()).toBe(200);
  const after = await response.json();
  expect(after.expires_at).toBe(before.expires_at);
  expect(response.headers()["set-cookie"]).toBeUndefined();
});

test("signing out revokes the sign-in, closes every door, and other tabs follow", async () => {
  const other = await context.newPage();
  await other.goto(appConfig.home);
  await expect(other.getByRole("navigation", { name: "Main", exact: true })).toBeVisible();
  await page.getByRole("button", { name: /^Account/ }).click();
  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(page).toHaveURL(/\/sign-in\?signed_out=1$/);
  // The other tab heard it (BroadcastChannel) and left the workspace too.
  await expect(other).toHaveURL(/\/sign-in\?signed_out=1$/);
  await other.close();
  await expect(page.getByRole("main").getByRole("status")).toContainText(`You are signed out of ${appConfig.name}`);
  expect(await sessionOf(context)).toEqual({ signed_in: false });
  const api = await page.request.get("/api/v1/anything");
  expect(api.status()).toBe(401);
  await page.goto(appConfig.home);
  await page.waitForURL(url => !url.href.startsWith(BASE), { timeout: 30_000 });
  expect(new URL(page.url()).pathname).toBe("/authorize");
  expect(errors.filter(error => !error.includes("401"))).toEqual([]);
});
