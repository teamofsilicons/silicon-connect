# Silicon Connect website

Last updated: 2026-12-26

Next.js 16, React 19 and [Silicon UI](https://www.npmjs.com/package/@teamofsilicons/silicon-ui). The site is a "backend for
frontend": the browser only talks to this origin, and the Next server calls the Silicon Connect API with the account's
token. Tokens stay in sealed HTTP-only cookies; sign-in is Silicon Accounts' hosted flow with PKCE.

## How a request runs

1. A page load goes through `proxy.ts`. It refreshes the sign-in when needed, sends signed-out visitors of the workspace
   to the sign-in, and sets the security headers.
2. In the browser, `lib/connect.ts` calls this site's `/api/...`. `app/api/[...path]/route.ts` checks that the request
   comes from this site, opens the cookie, adds the token and passes the request on to the service. It also signs the
   token with `APP_SECRET`: the service takes answers to confirmations only from this website.
3. `app/auth/` has the sign-in: `sign-in` sends the browser to Silicon Accounts, `callback` exchanges the code, `refresh`
   and `sign-out` do what they say. `lib/server/tokens.ts` talks to Silicon Accounts.
4. The catalog pages are rendered on the server from the service's public answers (`lib/server/catalog.ts`).
5. Other sites do not go through this one: they call the service itself, with a token of their own. `app/interface-api`
   only shows the service's API reference.

## Pages

- Public: the landing page (`components/site/`), the catalog and its entries, the docs, the privacy policy, the terms,
  sign-in.
- Signed in (`components/workspace/`, one file per area): connections with their tools, access, account and resources;
  permission requests; questions a service asks before it runs a tool; the catalog and your own MCPs with their public release; permissions; organizations; activity;
  hosts; settings; and the release review for accounts in `CONNECT_ADMINS`.

Slack lets other workspaces in only through an app of their own. Its service page has the steps and a link to Slack's form,
filled in from the catalog's scopes (`lib/slack.ts`).

`lib/app.config.ts` holds the name, links and navigation; `lib/connect.ts` every call to the API; `styles/global.css` the
few styles on top of Silicon UI. `scripts/hero_art.py` draws `public/hero.webp` and `public/og.png`.

## Local setup

Use Node 24 and the pnpm version pinned in package.json. From the repository root, start the service with fixture
providers and a fake Silicon Accounts, or run `scripts/dev-accounts.sh` for the real one (see `scripts/README.md`):

```sh
python3 tests/e2e/serve.py            # service on 4251, fixture MCPs on 4252, fake Accounts on 4253
cd web
corepack enable
pnpm install --frozen-lockfile
cp .env.example .env.local            # fill in the blanks
pnpm dev
```

The fake Accounts has no hosted pages, so signing in by hand needs the real one.

| Variable | Purpose |
| --- | --- |
| `APP_ID` | Defaults to `silicon-connect`. |
| `APP_SECRET` | Silicon Accounts app credential, server only. The service must hold the same one. |
| `SILICON_ACCOUNTS_BACKEND_URL` | The Silicon Accounts backend. Default: the public one. |
| `SILICON_ACCOUNTS_URL` | Origin of the Accounts pages with the hosted sign-in. Default: what the Accounts backend says. |
| `SILICON_CONNECT_BACKEND_URL` | Product API origin (`http://127.0.0.1:4241` locally). Default: the public one. |
| `SESSION_SECRET` | At least 32 random bytes for sealed cookies; rotation signs browsers out. |
| `SILICON_CONNECT_URL` | Website origin; its `/auth/callback` must be registered. |
| `EXTRA_IMG_ORIGINS` | Optional image/media origins for local fixtures or account photos. |
| `EXTRA_ORIGINS` | Optional additional origins of this website for write requests. |

Default addresses are in `lib/endpoints.ts`.

Values are validated at server startup and read at request time. External production origins require HTTPS. Cookies use Secure and the __Host prefix on HTTPS. The proxy forwards only allowlisted headers and refreshes access tokens on the server; state-changing requests require the site's Origin. Browser paths `/api/api/v1/...` forward to the backend's `/api/v1/...`.

## Verification

```sh
pnpm typecheck
pnpm lint
pnpm test
pnpm test:e2e      # starts the service, the fixtures and Next itself; needs Rust and Python 3.11+
pnpm build
```

The browser tests follow one connection from setup through a Silicon's request, the answer, a call and its removal, answer a
service's confirmations, and check the shell, refresh concurrency, cross-site requests, the phone layout and WCAG 2.2 AA on every page.
`E2E_CHANNEL=chrome` uses the installed Chrome instead of Playwright's Chromium. They do not cover organizations, real
Tings or the hosted sign-in pages.

## Deployment

Vercel: project root `web`, the checked-in Next configuration and the environment above; see `deploy/vercel.md`. Self-hosting: `NEXT_OUTPUT=standalone pnpm build`, copy `public` and `.next/static` into `.next/standalone`, then run `server.js` behind the site's TLS proxy.

`web/vercel.json` selects Next.js and pnpm. The backend bundle contains only the Rust service. Result-file downloads use a short-lived, single-use ticket URL from the backend, avoiding platform upload/download body limits.

## Settings and data

`lib/server/env.ts` checks the settings. The site has no database of its own: only the sign-ins
below. A changed `SESSION_SECRET` signs everybody out.

## Durable browser sessions

`lib/server/refresh-store.ts` and `refresh-state.ts` hold the current session and a random refresh operation key before
calling Accounts. A compare-and-set update prevents late responses from overwriting newer tokens or a saved sign-out.
Existing sealed cookies are adopted atomically. Cookies remain HttpOnly and encrypted; server state is encrypted with
`SESSION_SECRET`, with a separate purpose for each record. Keep that secret stable across deployments.

Production requires either `REFRESH_STATE_TABLE` plus `REFRESH_STATE_REGION` (DynamoDB, consistent reads and conditional
writes), or `REFRESH_STATE_PATH` on a durable, private local volume shared by all web processes on one host. Vercel
requires DynamoDB; `REFRESH_STATE_ROLE_ARN` selects an app-specific Vercel OIDC role with GetItem/PutItem permissions.
EC2 can use its instance role. Never share a development store with production. Development defaults to
`.dev/refresh-state.sqlite`; its parent directory and database are private. Configure DynamoDB TTL on `expires`.

Storage failures, transport failures, 5xx and recovery conflicts preserve the session and return a retryable error.
Recovered absolute access-token expiry is respected, including zero remaining lifetime: the successor is saved before
rotating again. Only a definitive `invalid_grant` ends the sign-in. Sign-out is saved before the cookie is cleared.
Tests in `tests/refresh-recovery.test.ts` cover competing refreshes, process restart, lost replies, expired recovery,
stale cookies, storage failure and sign-out racing a refresh. All replicas must use this protocol before traffic is
switched; do not roll back to the old token-refresh code once these sessions are in use.
