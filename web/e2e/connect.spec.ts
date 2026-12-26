/** What Silicon Connect is for: connect a tool once, let a Silicon ask, answer each tool, see its calls, take it back. */
import { expect, test, type BrowserContext, type Page } from "@playwright/test";
import { account, appConfig, PROVIDERS, signedIn, watchErrors, type Person } from "./support";

test.describe.configure({ mode: "serial" });

let owner: Page, silicon: Page, scout: Person, connection = "", call = "";
const contexts: BrowserContext[] = [];
let errors: string[][] = [];

test.beforeAll(async ({ browser }) => {
  const carbon = await account("carbon", "alex");
  scout = await account("silicon", "scout", carbon.uuid);
  for (const who of [carbon, scout]) contexts.push(await signedIn(browser, who));
  owner = await contexts[0]!.newPage();
  silicon = await contexts[1]!.newPage();
  errors = [owner, silicon].map(watchErrors);
});
test.afterAll(async () => { for (const context of contexts) await context.close(); });

test("a Carbon adds a connection and signs it in to its provider", async () => {
  await owner.goto("/connections");
  await owner.getByRole("link", { name: "Add it yourself" }).click();
  await owner.getByLabel("Name", { exact: true }).fill("mail");
  await owner.getByLabel("Server address").fill(`${PROVIDERS}/mcp/bearer`);
  await owner.getByRole("button", { name: "Continue" }).click();
  await expect(owner).toHaveURL(/\/connections\/[^/]+\/account$/);
  connection = new URL(owner.url()).pathname.replace(/\/account$/, "");
  await owner.getByText("Use an API key or token instead").click();
  await owner.getByLabel("Name for this account").fill("Work");
  await owner.getByLabel("Secret", { exact: true }).fill("fixture-owner-token");
  await owner.getByRole("button", { name: "Save" }).click();
  await expect(owner.getByText("Connected: Work")).toBeVisible();
  await owner.getByRole("button", { name: "Tools", exact: true }).click();
  // The fixture lists its tools over several pages; all of them show.
  await expect(owner.getByRole("switch")).toHaveCount(7);
});

test("its Silicon asks for three tools and the Carbon answers each one", async () => {
  await silicon.goto("/requests/new");
  await silicon.getByRole("combobox", { name: "Connection" }).click();
  await silicon.getByRole("option", { name: /^mail/ }).click();
  for (const tool of ["echo", "write", "whoami"]) await silicon.getByRole("checkbox", { name: tool }).click();
  await silicon.getByLabel("Why").fill("To summarize customer mail every morning");
  await silicon.getByRole("button", { name: "Send request" }).click();
  await expect(silicon.getByText("Waiting for an answer")).toBeVisible();

  await owner.goto("/connections");
  await owner.getByRole("link", { name: "Answer it" }).click();
  await expect(owner.getByText("To summarize customer mail every morning")).toBeVisible();
  await owner.getByRole("switch", { name: "write" }).click(); // Everything starts switched on.
  await owner.getByLabel(/^Note/).fill("Ask me before you write.");
  await owner.getByRole("button", { name: "Allow", exact: true }).click();
  await expect(owner.getByText("Partly allowed")).toBeVisible();

  await silicon.reload();
  await expect(silicon.getByText("Ask me before you write.")).toBeVisible();
});

test("the Silicon can use what was approved and nothing else", async () => {
  await silicon.goto(connection);
  const row = (name: string) => silicon.getByRole("listitem").filter({ has: silicon.getByText(name, { exact: true }) });
  await expect(row("write").getByText("Not approved")).toBeVisible();
  await row("echo").getByRole("button", { name: "Try it" }).click();
  await silicon.getByLabel("Input (JSON)").fill('{"message": "hello from the browser"}');
  await silicon.getByRole("button", { name: "Run" }).click();
  await expect(silicon.getByRole("dialog").getByText(/provider-owner.*hello from the browser/).first()).toBeVisible();
  const id = connection.split("/").pop();
  const refused = await silicon.evaluate(async path => (await fetch(path, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ method: "tools/call", params: { name: "write", arguments: {} } }) })).status, `/api/api/v1/connections/${id}/mcp`);
  expect(refused).toBe(403);
});

test("the Carbon sees the call, then takes the permission back", async () => {
  await owner.goto("/activity");
  await owner.getByRole("link", { name: /echo.*scout/ }).first().click();
  await expect(owner.getByText("hello from the browser").first()).toBeVisible();
  call = owner.url();
  await owner.goto("/access");
  await expect(owner.getByText("2 tools")).toBeVisible();
  await owner.getByRole("button", { name: "Remove" }).click();
  await owner.waitForTimeout(600); // The button turns into the question.
  await owner.getByRole("button", { name: "Remove" }).last().click();
  await expect(owner.getByText("You added nobody")).toBeVisible();
  await silicon.goto("/connections");
  await expect(silicon.getByRole("heading", { name: "Connect a service" })).toBeVisible();
  await expect(silicon.getByRole("link", { name: /^mail/ })).toHaveCount(0);
});

test("disconnecting the account erases the answers, and the call says so", async () => {
  await owner.goto(`${connection}/account`);
  await expect(owner.getByText("Disconnecting it erases the answers of its calls.")).toBeVisible();
  await owner.getByRole("button", { name: "Disconnect" }).click();
  await owner.waitForTimeout(600); // The button turns into the question.
  await owner.getByRole("button", { name: "Disconnect" }).last().click();
  await expect(owner.getByText("Not connected")).toBeVisible();
  await owner.goto(call);
  await expect(owner.getByText("The answer was erased")).toBeVisible();
  await expect(owner.getByText("hello from the browser")).toHaveCount(0);
});

test("an MCP of your own works at once and waits for review before everybody sees it", async () => {
  await owner.goto("/mine/new");
  await owner.getByLabel("Name").fill("Weather notes");
  await owner.getByLabel("What it does").fill("Looks up the weather.");
  await owner.getByLabel("Server address").fill("https://mcp.example.com/mcp");
  await owner.getByRole("button", { name: "Add", exact: true }).click();
  await expect(owner.getByRole("heading", { level: 1, name: "Weather notes" })).toBeVisible();
  await expect(owner.getByText("Only shared by you")).toBeVisible();
  const { data } = await (await owner.request.get("/api/api/v1/catalog")).json();
  expect(data.some((entry: { name: string }) => entry.name === "Weather notes")).toBe(false);
});

test("every page fits a phone", async () => {
  await owner.setViewportSize({ width: 390, height: 844 });
  for (const path of [...appConfig.nav.filter(item => !item.admin).map(item => item.href), connection, `${connection}/access`, `${connection}/account`, "/services/gmail", "/connections/new", "/requests/new", "/", "/catalog", "/docs"]) {
    await owner.goto(path);
    await expect(owner.getByRole("heading", { level: 1 })).toBeVisible();
    expect(await owner.evaluate(() => document.documentElement.scrollWidth - innerWidth), path).toBeLessThanOrEqual(0);
  }
  expect(errors.flat()).toEqual([]);
});
