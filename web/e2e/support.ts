/**
 * Helpers for the browser tests. They run on the fixture stack (tests/e2e/serve.py): the real Silicon Connect service,
 * a fake Silicon Accounts and fixture MCP servers.
 */
import type { Browser, BrowserContext, Page } from "@playwright/test";
import { appConfig } from "../lib/app.config";
import { seal, unseal } from "../lib/server/seal";
import type { StoredSession } from "../lib/server/session";

export { appConfig };

export const BASE = process.env.E2E_BASE_URL ?? "http://127.0.0.1:4240";
export const ACCOUNTS = process.env.SILICON_ACCOUNTS_BACKEND_URL!;
export const PROVIDERS = process.env.E2E_PROVIDERS_URL!;

const SESSION_COOKIE = `${appConfig.appId.replace(/-/g, "_")}_session`;
type Kind = "carbon" | "silicon";
export interface Person { uuid: string; id: string }

async function fixture<T>(path: string, body: object): Promise<T> {
  const response = await fetch(`${ACCOUNTS}/fixture/${path}`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
  if (!response.ok) throw new Error(`the fake Silicon Accounts refused ${path}: ${response.status} ${await response.text()}`);
  return (await response.json()) as T;
}

/** A new Carbon, or a Silicon in somebody's care, with a handle of its own per run. */
export const account = (kind: Kind, name: string, custodian?: string) =>
  fixture<Person>("accounts", { kind, handle: `${name}${Date.now().toString(36)}`, display_name: name, custodian });

/** The Carbon that tests/e2e/run.py names in CONNECT_ADMINS. */
export const admin = async (): Promise<Person> => (await (await fetch(`${ACCOUNTS}/fixture/accounts/admin`)).json()) as Person;

/**
 * A browser signed in as that account. The fake Silicon Accounts has no hosted pages, so the test seals the cookie that
 * /auth/callback would have written (tests/auth.test.ts covers the callback itself).
 */
export async function signedIn(browser: Browser, who: Person, options: Parameters<Browser["newContext"]>[0] = {}): Promise<BrowserContext> {
  const token = await fixture<{ access_token: string; refresh_token: string; expires_in: number; scope?: string; account: { kind: Kind; id: string; display_name?: string } }>("token", { uuid: who.uuid });
  const now = Date.now();
  const session: StoredSession = {
    v: 1, ab: ACCOUNTS, at: token.access_token, rt: token.refresh_token, ae: now + token.expires_in * 1000, re: now + 86_400_000, scope: token.scope ?? "",
    acct: { uuid: who.uuid, kind: token.account.kind, id: token.account.id, display_name: token.account.display_name ?? "", pfp_url: null, custodian: null },
  };
  const context = await browser.newContext({ baseURL: BASE, reducedMotion: "reduce", ...options });
  await context.addCookies([{ name: SESSION_COOKIE, value: seal(session, "session", process.env.E2E_SESSION_SECRET!), url: BASE, httpOnly: true, sameSite: "Lax" }]);
  return context;
}

export interface SessionAnswer {
  signed_in: boolean;
  account?: { uuid: string; id: string; kind: "carbon" | "silicon"; display_name: string; pfp_url: string | null };
  expires_at?: string;
}

/** What /auth/session says (from the sealed cookie alone). */
export async function sessionOf(context: BrowserContext): Promise<SessionAnswer> {
  const response = await context.request.get(`${BASE}/auth/session`);
  return (await response.json()) as SessionAnswer;
}

/** A state-changing call the way the pages make it (same-origin, with Origin). */
export function sameOrigin(extra: Record<string, string> = {}): Record<string, string> {
  return { Origin: BASE, "Sec-Fetch-Site": "same-origin", ...extra };
}

/** The session the browser's cookie holds (opened with the server's secret, as only a test may). */
export async function storedSession(context: BrowserContext): Promise<{ session: StoredSession; raw: string }> {
  const cookie = (await context.cookies(BASE)).find(entry => entry.name === SESSION_COOKIE);
  const session = unseal<StoredSession>(cookie?.value, "session", process.env.E2E_SESSION_SECRET!);
  if (!cookie || !session) throw new Error(`no ${SESSION_COOKIE} cookie this test can open`);
  return { session, raw: cookie.value };
}

/** Puts a session back into the browser's cookie, optionally with its access token expiring in `ms`. */
export async function putSession(context: BrowserContext, session: StoredSession, expiresInMs?: number): Promise<void> {
  const cookie = (await context.cookies(BASE)).find(entry => entry.name === SESSION_COOKIE)!;
  const value = expiresInMs === undefined ? session : { ...session, ae: Date.now() + expiresInMs };
  await context.addCookies([{ ...cookie, value: seal(value, "session", process.env.E2E_SESSION_SECRET!) }]);
}

/**
 * Collects what a page reports as broken: uncaught errors and console errors (hydration mismatches among them). A test
 * ends with `expect(errors).toEqual([])`.
 */
export function watchErrors(page: Page): string[] {
  const errors: string[] = [];
  page.on("pageerror", error => errors.push(`pageerror: ${error.message.split("\n")[0]}`));
  page.on("console", message => {
    if (message.type() !== "error") return;
    const text = message.text();
    // A failed request already fails its own assertion; the browser's own log line for it is not a page error.
    if (/^Failed to load resource/.test(text)) return;
    errors.push(`console: ${text.split("\n")[0]}`);
  });
  return errors;
}
