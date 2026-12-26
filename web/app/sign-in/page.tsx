/**
 * /sign-in: the front door, and where a sign-in that did not finish lands (/auth/callback sends ?error=<code>). Each
 * code shows fixed words: the address's own error_description is never shown (anyone could put words in a link). A
 * Carbon who cancelled (error=access_denied) gets a friendly page, not an error. "Continue with Silicon Accounts" is a
 * plain link to /auth/sign-in (a full navigation, never prefetched: starting a sign-in sets a cookie).
 */
import type { Metadata } from "next";
import { Alert } from "@teamofsilicons/silicon-ui/alert";
import { ButtonLink } from "@teamofsilicons/silicon-ui/button-link";
import { Wordmark } from "@/components/brand";
import { appConfig } from "@/lib/app.config";
import { getSession } from "@/lib/server/rsc";
import { safeReturnPath } from "@/lib/server/session";
import { accountsOrigin } from "@/lib/server/site";
import styles from "@/components/site/page.module.css";

export const metadata: Metadata = { title: "Sign in", robots: { index: false, follow: true } };

const ERRORS: Record<string, string> = {
  state_mismatch: "That sign-in was started in another tab, or took longer than 10 minutes. Start it again from here.",
  missing_code: "The sign-in came back without a code. Start it again.",
  exchange_failed: `Silicon Accounts did not accept the sign-in's code, so ${appConfig.name} could not finish it. Start again; if it keeps happening, tell the people who run ${appConfig.name}.`,
  accounts_unreachable: "Silicon Accounts could not be reached to finish the sign-in. Check your connection, then try again.",
  login_required: "Silicon Accounts needs you to sign in again.",
  interaction_required: "Silicon Accounts needs you to sign in again.",
  consent_required: "Silicon Accounts needs you to confirm what is shared. Start again.",
  server_error: "Silicon Accounts had a problem finishing the sign-in. Try again in a moment.",
  temporarily_unavailable: "Silicon Accounts is busy for a moment. Try again shortly.",
  invalid_scope: `${appConfig.name} asked for details Silicon Accounts does not offer, so the sign-in stopped. Its maintainers need to fix the requested scopes.`,
  unauthorized_client: `${appConfig.name} is not set up for this sign-in at Silicon Accounts yet. Its maintainers need to check its sign-in setup.`,
  invalid_request: `Silicon Accounts refused the sign-in request. Start again; if it keeps happening, tell the people who run ${appConfig.name}.`,
};

export default async function SignInPage({ searchParams }: PageProps<"/sign-in">) {
  const query = await searchParams;
  const one = (value: string | string[] | undefined) => (Array.isArray(value) ? value[0] : value) ?? null;
  const error = one(query.error);
  const reason = one(query.reason);
  const signedOut = one(query.signed_out) === "1";
  const back = safeReturnPath(one(query.return_to) ?? appConfig.home);
  const session = await getSession();
  const start = `/auth/sign-in${back !== "/" ? `?return_to=${encodeURIComponent(back)}` : ""}`;
  const accounts = await accountsOrigin();

  const cancelled = error === "access_denied";
  const message = error && !cancelled ? ERRORS[error] ?? "The sign-in did not finish. Start it again." : null;
  const known = session && !error && !reason;
  return (
    <main id="main" className={styles.lone}>
      <section className={styles.card} aria-labelledby="sign-in-title">
        <a href="/" className={styles.brand} aria-label={`${appConfig.name}, home`}><Wordmark /></a>
        <h1 id="sign-in-title">{cancelled ? "You cancelled signing in" : reason === "session_ended" ? "Sign in again" : `Sign in to ${appConfig.name}`}</h1>
        {message ? <Alert tone="danger" title="The sign-in did not finish">{message}</Alert>
          : reason === "session_ended" ? <Alert title="Your sign-in ended">You signed out somewhere else, or it was revoked. Sign in again to carry on where you were.</Alert>
          : signedOut ? <Alert title={`You are signed out of ${appConfig.name}`}>Your Silicon Accounts sign-in is untouched.</Alert>
          : null}
        <p>
          {cancelled ? `Nothing was shared with ${appConfig.name}, and you are not signed in.`
            : known ? <>You are signed in as <strong>{session.account.display_name}</strong> ({session.account.id}).</>
            : "Use your Silicon Accounts account: Google, Apple, email or phone. New here? You can create one on the next page."}
        </p>
        <div className={styles.stack}>
          <ButtonLink href={known ? back : start}>{known ? `Continue to ${appConfig.name}` : "Continue with Silicon Accounts"}</ButtonLink>
          {known && <ButtonLink href={`/auth/sign-in?prompt=select_account&return_to=${encodeURIComponent(back)}`} variant="ghost">Use another account</ButtonLink>}
          {cancelled && <ButtonLink href="/" variant="ghost">Back to the home page</ButtonLink>}
        </div>
        <p className={styles.fine}>Your sign-in stays on our server; the browser never holds your tokens. Silicons sign in from the <a href="/docs#silicons">command line</a>. Your account lives at <a href={accounts}>{accounts.replace(/^https?:\/\//, "")}</a>.</p>
      </section>
    </main>
  );
}
