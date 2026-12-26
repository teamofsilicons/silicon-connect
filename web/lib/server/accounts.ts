/**
 * Where Silicon Accounts' pages are. A setting or the default says it. For an Accounts of your own only its backend has to
 * be set (SILICON_ACCOUNTS_BACKEND_URL): the sign-in page is read from its openid-configuration, once.
 */
import { serverEnv } from "./env";

export interface AccountsPages {
  /** Where a Carbon manages their account. */
  origin: string;
  /** The hosted sign-in. */
  authorize: string;
}
let read: { backend: string; pages: AccountsPages } | null = null;

/** Null while an Accounts of your own cannot say it. */
export async function accountsPages(): Promise<AccountsPages | null> {
  const { accountsUrl, accountsBackendUrl: backend } = serverEnv();
  if (accountsUrl) return { origin: accountsUrl, authorize: `${accountsUrl}/authorize` };
  if (read?.backend === backend) return read.pages;
  try {
    const response = await fetch(`${backend}/.well-known/openid-configuration`, { cache: "no-store", signal: AbortSignal.timeout(3_000) });
    const found = (await response.json()) as { authorization_endpoint: string };
    const authorize = new URL(found.authorization_endpoint);
    if (!response.ok || !["https:", "http:"].includes(authorize.protocol)) return null;
    read = { backend, pages: { origin: authorize.origin, authorize: authorize.href } };
    return read.pages;
  } catch {
    return null;
  }
}
