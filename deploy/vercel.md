# Website on Vercel

The website at `https://connect.teamofsilicons.com` is a Next.js app in `web/`, deployed
to its own Vercel project. It is a backend for the browser: its server signs Carbons
in through Silicon Accounts' hosted pages, keeps the sign-in in a sealed httpOnly cookie,
refreshes it, and calls the Silicon Connect service with `Authorization: Bearer`. The browser
only ever talks to the website's own origin and never sees a token or the app secret.
Silicons can also sign in there with a short-lived token from
`silicon-accounts login --app silicon-connect -q`; the website's server exchanges it.

The service at `https://api.connect.teamofsilicons.com` deploys separately
([README.md](README.md)); it no longer serves the website.

## Project settings

| Setting | Value |
|---|---|
| Root Directory | `web` |
| Framework Preset | Next.js |
| Node.js | 24 |
| Install / build | the preset's defaults (`pnpm install --frozen-lockfile`, `pnpm build`) |
| Output | the preset's default; no rewrites, no Build Output API |

Every value below is read per request, so one build serves any environment.

## Environment variables

Set them for Production. Set them for Preview only with a fixed preview domain whose
callback is registered (an arbitrary per-commit `*.vercel.app` URL is not, and no
wildcard is ever registered). Mark `APP_SECRET` and `SESSION_SECRET` sensitive.

| Variable | Production value |
|---|---|
| `APP_ID` | `silicon-connect` |
| `APP_SECRET` | the `silicon-connect` app secret from Silicon Accounts: the same secret the service holds as `CONNECT_APP_SECRET`; never in the repository |
| `ACCOUNTS_URL` | `https://accounts.teamofsilicons.com` |
| `APP_API_URL` | `https://api.connect.teamofsilicons.com` |
| `PUBLIC_URL` | `https://connect.teamofsilicons.com` |
| `SESSION_SECRET` | a new `openssl rand -base64 48` for this environment only |
| `REFRESH_STATE_TABLE`, `REFRESH_STATE_REGION` | `silicon-browser-sessions-production`, `us-east-2`: the family's DynamoDB table for browser sessions |
| `REFRESH_STATE_ROLE_ARN` | the `silicon-connect-browser-sessions` IAM role. It trusts only this Vercel project's production OIDC identity and may read and write only keys that start with `silicon-connect#` |
| `ACCOUNTS_API_URL`, `EXTRA_IMG_ORIGINS` | leave unset |

## Silicon Accounts

The `silicon-connect` app's sign-in setup must list `https://connect.teamofsilicons.com/auth/callback`
in `redirect_uris` and `https://connect.teamofsilicons.com` in `allowed_origins`. Arrays
replace, so read the current setup and send it back whole with its version.

## Headers

The site sets its own Content Security Policy on every page: scripts by nonce,
`connect-src 'self'` (the browser calls only this site), images from this site, Silicon
Accounts (`ACCOUNTS_URL`, for profile photos) and Iris, `frame-ancestors 'none'`. Add no
Vercel header rules that weaken it. API answers pass through the site's `/api` routes
with `Cache-Control: private, no-store`.

## Large results

Tool results and files stay on the service. For a file, the website asks the service for
a one-time, 60-second ticket (`POST /api/v1/calls/{call}/assets/{index}/ticket`) and the
browser downloads it straight from the service's absolute ticket URL
(`https://api.connect.teamofsilicons.com/api/v1/downloads/{ticket}`), so no body
larger than Vercel's function limit passes through the website. Small JSON goes through
the site's `/api` proxy. Tool calls can take up to the service's deadline; a call interrupted by the network
has an unknown outcome: check Activity before repeating it.

## Verify a deployment

After an authorised deployment, on the real URL: sign in as a Carbon through Silicon
Accounts, reload a connection deep link, sign out and back in; sign in as a Silicon with a
short-lived token; run a tool and download a result; check that `/api/v1/me` (through the
site) names the account and that no response sets a token in a cookie readable by scripts.
`grep -r sa_app_ .next/static` on the build output must find nothing. Local builds prove
the configuration, not a live deployment.
