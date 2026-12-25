/**
 * The session for Server Components: `getSession()` reads the sealed cookie, `requireSession()` also sends a visitor
 * without one to the hosted sign-in and back. Neither can write cookies, so neither refreshes: proxy.ts does.
 */
import "server-only";
import { cookies, headers } from "next/headers";
import { redirect } from "next/navigation";
import { ApiError } from "../errors";
import { freshSession } from "./fresh";
import { clientHeaders, safeReturnPath, sessionCookieName, sessionFromCookie, type SessionAccount, type StoredSession } from "./session";

/** What a page may know about the session: never the tokens. */
export interface PublicSession {
  account: SessionAccount;
  /** When the access token expires (epoch ms); the browser's session keeper refreshes ahead of it. */
  expiresAt: number;
  scope: string;
}

/** The path being rendered (proxy.ts passes it as x-kit-path), for return_to. */
async function currentPath(): Promise<string> {
  return safeReturnPath((await headers()).get("x-kit-path"));
}

async function storedSession(): Promise<StoredSession | null> {
  const store = await cookies();
  const state = await freshSession(sessionFromCookie(store.get(sessionCookieName())?.value), "api", clientHeaders({ headers: await headers() }));
  if (state.kind === "unavailable") throw new ApiError({ status: state.status, code: state.code, message: state.message });
  return state.kind === "fresh" ? state.session : null;
}

const toPublic = (session: StoredSession): PublicSession => ({ account: session.acct, expiresAt: session.ae, scope: session.scope });

/** The signed-in account, or null. Reads the sealed cookie only (no network). */
export async function getSession(): Promise<PublicSession | null> {
  const session = await storedSession();
  return session ? toPublic(session) : null;
}

/** The signed-in account; without one, a redirect to the hosted sign-in that comes back to `returnTo` (this page). */
export async function requireSession(returnTo?: string): Promise<PublicSession> {
  const session = await storedSession();
  if (session) return toPublic(session);
  const back = safeReturnPath(returnTo ?? (await currentPath()));
  redirect(`/auth/sign-in?return_to=${encodeURIComponent(back)}`);
}
