/** A service asks before it runs a tool: the Carbon answers on a page, its Silicon never can. */
import { readFileSync } from "node:fs";
import { expect, test, type BrowserContext, type Page } from "@playwright/test";
import { account, BASE, PROVIDERS, sameOrigin, signedIn, storedSession, watchErrors } from "./support";

test.describe.configure({ mode: "serial" });

let owner: Page, silicon: BrowserContext, connection = "";
const contexts: BrowserContext[] = [];
let errors: string[];
const API = `${BASE}/api/api/v1`;

/** What the service answers the Silicon's call. */
async function call(tool: string, to: string) {
  const response = await silicon.request.post(`${API}/connections/${connection}/mcp`, { headers: sameOrigin(), data: { method: "tools/call", params: { name: tool, arguments: { to } } } });
  const body = await response.json();
  return { status: response.status(), body, question: String(body.error?.message ?? "").split("/").pop()! };
}
/** axe-core's WCAG 2.2 AA rules, as in a11y.spec.ts, which has no question to open. */
async function audit() {
  await owner.waitForTimeout(500); // The panel has faded in.
  await owner.evaluate(readFileSync("node_modules/axe-core/axe.min.js", "utf8"));
  const found = await owner.evaluate(async () => (await (window as unknown as { axe: { run: (options: object) => Promise<{ violations: { id: string; nodes: { target: string[] }[] }[] }> } }).axe
    .run({ runOnly: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"] })).violations.map(item => `${item.id}: ${item.nodes.map(node => node.target.join(" ")).join(", ")}`));
  expect(found.filter(item => !/^label-content-name-mismatch: [^,]*account-menu[^,]*$/.test(item))).toEqual([]);
}
const sent = async () => ((await (await fetch(`${PROVIDERS}/fixture/stats`)).json()).calls as { account: string; answer: string; arguments: { to: string } }[]).filter(item => item.account === "asking");

test.beforeAll(async ({ browser }) => {
  const carbon = await account("carbon", "robin");
  const scout = await account("silicon", "helper", carbon.uuid);
  for (const who of [carbon, scout]) contexts.push(await signedIn(browser, who));
  silicon = contexts[1]!;
  owner = await contexts[0]!.newPage();
  errors = watchErrors(owner);
  const created = await contexts[0]!.request.post(`${API}/connections`, { headers: sameOrigin(), data: { name: "asking", transport: "http", url: `${PROVIDERS}/mcp/asking`, auth_mode: "none", visibility: "circle" } });
  expect(created.ok(), await created.text()).toBe(true);
  connection = (await created.json()).data.id;
});
test.afterAll(async () => { for (const context of contexts) await context.close(); });

test("the Carbon finds the question under Requests, reads it and allows it once", async () => {
  const { status, body, question } = await call("send_message", "dana@example.com");
  expect(status).toBe(409);
  expect(body.error.code).toBe("confirmation_required");
  const forged = await silicon.request.post(`${API}/confirmations/${question}`, { headers: sameOrigin(), data: { choice: "ALLOW_ONCE" } });
  expect(forged.status()).toBe(403);
  // Nor can a program with the Carbon's own token, directly or through this website's open API.
  const { session } = await storedSession(contexts[0]!);
  for (const api of [`${process.env.APP_API_URL}/api/v1`, `${BASE}/interface/api/v1`]) {
    const answer = await fetch(`${api}/confirmations/${question}`, { method: "POST", headers: { Authorization: `Bearer ${session.at}`, "Content-Type": "application/json" }, body: JSON.stringify({ choice: "ALLOW_ONCE" }) });
    expect([answer.status, (await answer.json()).error.code], api).toEqual([403, "website_required"]);
  }
  await owner.goto("/requests");
  await expect(owner.getByLabel("1 waiting")).toBeVisible();
  await owner.getByRole("link", { name: /helper wants to use send_message on asking/ }).click();
  await expect(owner).toHaveURL(new RegExp(`/confirmations/${question}$`));
  await expect(owner.getByRole("heading", { name: "Allow silicon-connect to use send_message?" })).toBeVisible();
  await expect(owner.getByRole("blockquote").getByText("To:")).toHaveText("To:"); // Bold, without its Markdown signs.
  await expect(owner.getByText('"to": "dana@example.com"')).toBeVisible();
  expect(await sent()).toEqual([]);
  await owner.getByRole("button", { name: "Allow once" }).click();
  await expect(owner.getByText("The tool ran.")).toBeVisible();
  await expect(owner.getByText("robin answered “Allow once”.")).toBeVisible();
  await expect(owner.getByLabel("1 waiting")).toHaveCount(0);
  expect((await sent()).map(item => item.answer)).toEqual(["ALLOW_ONCE"]);
});

test("trashing offers one-time choices only, and a no does nothing", async () => {
  const { question } = await call("trash_message", "dana@example.com");
  await owner.goto(`/confirmations/${question}`);
  await expect(owner.getByRole("button", { name: "Allow once" })).toBeVisible();
  await expect(owner.getByRole("button", { name: /Always/ })).toHaveCount(0);
  await owner.getByRole("button", { name: "Don't allow" }).click();
  await expect(owner.getByText("Nothing was done.")).toBeVisible();
  expect(await sent()).toHaveLength(1);
});

test("Always allow says what it means before it is chosen, on a phone too", async () => {
  const { question } = await call("send_message", "sam@example.com");
  // The fixture is not a Google address, so the page is told that it is.
  await owner.route(`**/api/api/v1/confirmations/${question}`, async route => {
    const response = await route.fetch();
    const body = await response.json();
    if (body.data) body.data.google = true;
    await route.fulfill({ response, json: body });
  });
  await owner.setViewportSize({ width: 390, height: 844 });
  await owner.goto(`/confirmations/${question}`);
  const card = owner.getByRole("region", { name: "Stop these questions" });
  await expect(card.getByText(/up to 90 days.*every Silicon that uses this Google account/)).toBeVisible();
  await expect(card.getByText(/What you allow in Silicon Connect still applies/)).toBeVisible();
  await expect(card.getByRole("link", { name: "Google Workspace Studio settings" })).toHaveAttribute("href", "https://studio.workspace.google.com/settings");
  expect(await owner.evaluate(() => document.documentElement.scrollWidth - innerWidth)).toBeLessThanOrEqual(0);
  await audit();
  if (process.env.E2E_SHOTS) await owner.screenshot({ path: `${process.env.E2E_SHOTS}/phone.png`, fullPage: true });
  await owner.setViewportSize({ width: 1440, height: 900 });
  await audit();
  if (process.env.E2E_SHOTS) await owner.screenshot({ path: `${process.env.E2E_SHOTS}/desktop.png`, fullPage: true });
  await card.getByRole("button", { name: "Always allow this tool" }).click();
  await expect(owner.getByText("The tool ran.")).toBeVisible();
  const next = await call("send_message", "kim@example.com");
  expect(next.status, JSON.stringify(next.body)).toBe(200);
  expect((await sent()).map(item => item.answer)).toEqual(["ALLOW_ONCE", "ALLOW_TOOL_ALWAYS", "remembered"]);
});

test("a Carbon that tries a tool itself is led to the question", async () => {
  await owner.goto(`/connections/${connection}/tools`);
  await owner.getByRole("listitem").filter({ hasText: "trash_message" }).getByRole("button", { name: "Try it" }).click();
  await owner.getByLabel("Input (JSON)").fill('{"to": "me@example.com"}');
  await owner.getByRole("button", { name: "Run" }).click();
  await owner.getByRole("link", { name: "Open the question" }).click();
  await owner.getByRole("button", { name: "Allow once" }).click();
  await owner.getByRole("link", { name: "See the call" }).click();
  await expect(owner.getByText("Done for me@example.com").first()).toBeVisible();
  expect(errors).toEqual([]);
});
