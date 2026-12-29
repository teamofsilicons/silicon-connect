/** Services: ask for one, an admin adds it, a Silicon of somebody else asks, and the person connects it and allows a part. */
import { expect, test, type BrowserContext, type Page } from "@playwright/test";
import { account, admin, PROVIDERS, signedIn, watchErrors } from "./support";

test.describe.configure({ mode: "serial" });

const NAME = `Notes ${Date.now().toString(36)}`;
let person: Page, silicon: Page, boss: Page, link = "", owner = "";
const contexts: BrowserContext[] = [];
let errors: string[][] = [];

test.beforeAll(async ({ browser }) => {
  const ada = await account("carbon", "ada");
  const bo = await account("carbon", "bo");
  const rex = await account("silicon", "rex", bo.uuid); // in the care of somebody else
  owner = ada.id;
  for (const who of [ada, rex, await admin()]) contexts.push(await signedIn(browser, who));
  [person, silicon, boss] = await Promise.all(contexts.map(context => context.newPage())) as [Page, Page, Page];
  errors = [person, silicon, boss].map(watchErrors);
});
test.afterAll(async () => { for (const context of contexts) await context.close(); });

test("a person asks for a service that is not listed", async () => {
  await person.goto("/connections");
  await person.getByLabel("Name of the service").fill(NAME);
  await person.getByRole("button", { name: "Ask for it", exact: true }).click();
  await expect(person.getByRole("listitem").filter({ hasText: NAME }).getByText("You asked for it")).toBeVisible();
  await person.goto("/admin");
  await expect(person.getByText("Only the people who run Silicon Connect can do this.")).toBeVisible();
});

test("an admin sees who waits, describes the service and adds it", async () => {
  await boss.goto("/admin");
  const card = boss.getByRole("article").filter({ hasText: NAME });
  await expect(card.getByText("1 person waits.")).toBeVisible();
  await card.getByRole("link", { name: "Edit" }).click();
  await boss.getByLabel("What it is").fill("Fixture notes");
  await boss.getByLabel("Address of its MCP server").fill(`${PROVIDERS}/mcp/oauth`);
  for (const [name, words, tool] of [["Read", "Read your notes", "echo"], ["Write", "Change your notes", "write"]]) {
    await boss.getByRole("button", { name: "Add a permission" }).click();
    await boss.getByLabel("Name", { exact: true }).last().fill(name!);
    await boss.getByLabel("In plain words").last().fill(words!);
    await boss.getByLabel("Tools", { exact: true }).last().fill(tool!);
  }
  await boss.getByRole("button", { name: "Save", exact: true }).click();
  await boss.getByRole("switch", { name: "Everybody can connect it" }).click();
  await expect(boss.getByText("Ready", { exact: true })).toBeVisible();
  await boss.goto("/admin");
  await expect(boss.getByText(NAME)).toHaveCount(0);
});

test("a Silicon of somebody else asks for it", async () => {
  await silicon.goto("/connections");
  link = await silicon.evaluate(async ([name, from]) => {
    const services = (await (await fetch("/api/api/v1/services")).json()).data as { name: string; slug: string }[];
    const service = services.find(item => item.name === name)!.slug;
    const answer = await fetch("/api/api/v1/requests", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ service, from, reason: "I keep your lists" }) });
    return (await answer.json()).data.url as string;
  }, [NAME, owner]);
  expect(link).toMatch(/\/requests\/[^/]+$/);
});

test("the person connects it from the request, in one press, and allows a part", async () => {
  await person.goto(new URL(link).pathname);
  await expect(person.getByText("I keep your lists")).toBeVisible();
  await expect(person.getByRole("button", { name: "Allow", exact: true })).toBeDisabled();
  const popup = person.waitForEvent("popup");
  await person.getByRole("button", { name: `Connect ${NAME}` }).click();
  const provider = await popup;
  await provider.getByRole("link", { name: "Continue" }).click();
  await expect(person.getByRole("button", { name: "Allow", exact: true })).toBeEnabled();
  await expect(person.getByRole("switch", { checked: true })).toHaveCount(2);
  await person.getByRole("switch", { name: "Write" }).click();
  await person.getByRole("button", { name: "Allow", exact: true }).click();
  await expect(person.getByText("Partly allowed")).toBeVisible();

  await silicon.goto("/connections");
  // The service has a link of the same name, which can be there first.
  await silicon.getByRole("link", { name: new RegExp(NAME) }).and(silicon.locator('[href^="/connections/"]')).click();
  await expect(silicon.getByText("You may use: 1 tool.")).toBeVisible();
});

test("the person changes it later, and signs in with an OAuth app of their own", async () => {
  await person.goto("/connections");
  await person.getByRole("link", { name: "Connected", exact: true }).click();
  await expect(person.getByText("Read", { exact: true }).first()).toBeVisible();
  await person.getByRole("tab", { name: "Advanced" }).click();
  await expect(person.getByRole("button", { name: "Sign in with my app" })).toBeAttached();
  for (const page of ["/connections", new URL(link).pathname]) {
    await person.setViewportSize({ width: 390, height: 844 });
    await person.goto(page);
    await expect(person.getByRole("heading", { level: 1 })).toBeVisible();
    expect(await person.evaluate(() => document.documentElement.scrollWidth - innerWidth), page).toBeLessThanOrEqual(0);
  }
  await boss.setViewportSize({ width: 390, height: 844 });
  for (const page of ["/admin", "/admin/keys", "/admin/services", "/admin/services/gmail"]) {
    await boss.goto(page);
    await expect(boss.getByRole("heading", { level: 1 })).toBeVisible();
    expect(await boss.evaluate(() => document.documentElement.scrollWidth - innerWidth), page).toBeLessThanOrEqual(0);
  }
  expect(errors.flat()).toEqual([]);
});

test("a service where every customer has their own server asks for its address and keys", async () => {
  await person.setViewportSize({ width: 390, height: 844 });
  await person.goto("/connections");
  await person.getByRole("link", { name: "Set up Salesforce" }).click();
  await expect(person.getByRole("heading", { name: "Connect your own Salesforce" })).toBeVisible();
  await expect(person.getByText(/Ask for/)).toHaveCount(0);
  await expect(person.getByRole("listitem").filter({ hasText: "copy the Server URL" })).toBeVisible();
  expect(await person.evaluate(() => document.documentElement.scrollWidth - innerWidth)).toBeLessThanOrEqual(0);

  let sent: unknown;
  await person.route("**/services/salesforce/connect", route => { sent = route.request().postDataJSON(); return route.abort(); });
  const url = "https://api.salesforce.com/platform/mcp/v1/d/acme/platform/sobject-all";
  await person.getByLabel("Server address").fill(url);
  await person.getByLabel("Client ID").fill("key");
  await person.getByLabel("Client secret").fill("secret");
  await person.getByRole("button", { name: "Sign in with my app" }).click();
  await expect.poll(() => sent).toEqual({ url, client_id: "key", client_secret: "secret" });
});

test("Slack's page says how another workspace connects, with Slack's form filled in", async () => {
  await person.setViewportSize({ width: 390, height: 844 });
  await person.goto("/services/slack");
  const form = person.getByRole("link", { name: "Open Slack’s form for a new app" });
  await expect(form).toBeVisible();
  expect(await form.getAttribute("href")).toContain(encodeURIComponent("/oauth/callback"));
  await expect(person.getByLabel("Client ID")).toBeVisible();
  expect(await person.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
});
