# Silicon Connect development

Last updated: 2026-12-26

## How the pieces fit

- `silicon-connect-core`: the wire types shared by the service and its clients.
- `silicon-connect-api`: the stateless HTTP client for `/api/v1`. Every request carries an explicit Silicon Accounts access
  token for the `silicon-connect` app. Nothing is retried, refreshed or read from disk.
- `silicon-connect-client`: the package Rust applications use. It re-exports `silicon-connect-api` and adds, behind
  features, sign-in with Silicon Accounts (`accounts`, default), one stored sign-in that refreshes itself (`session`) and
  local host support with the daemon (`local`).
- `silicon-connect-daemon`: the host daemon inside the CLI (`silicon-connect daemon run`). It asks the service for work
  with its host token, runs only connections in its local registry and journals every job.
- `silicon-connect-mcp`: MCP sessions over streamable HTTP and stdio.
- `silicon-connect-cli`: the `silicon-connect` command. It owns arguments, prompts, output and the files under the home.
  Everything else goes through `silicon-connect-client`, so the package can do whatever the CLI can.
- `silicon-connect-server`: the service (not published).

## The code of the command

A run goes through these files of `crates/cli/src`:

1. `args.rs` has every command, option and help text.
2. `main.rs` finds the home and the backend, gets a token that is still good, makes the request and prints the answer.
   `config`, `login`, `logout`, `accounts` and `docs` do not need a sign-in.
3. `signin.rs` signs in and out and decides which backend and Silicon Accounts to use. The default addresses are in
   `crates/core/src/endpoints.rs`.
4. `store.rs` reads and writes the files below the home. `local.rs` manages this computer's own MCPs and its daemon.

What surprises people: the README and this page are built into the command, so a change here is a change of the command.
A call whose answer was lost is never sent again.

## Signing in

The CLI is a public client at Silicon Accounts: it holds no secret.

- Carbons: `POST {SILICON_ACCOUNTS_BACKEND_URL}/v1/device/authorize` with `client_id=silicon-connect`, then poll `POST /v1/oauth/token`
  with `grant_type=urn:ietf:params:oauth:grant-type:device_code`. Wait `interval` seconds, and 5 more after each
  `slow_down`, until approved, `access_denied` or `expired_token` (10 minutes).
- Silicons: `POST /v1/oauth/token` with `grant_type=urn:silicon:params:oauth:grant-type:slt`, the short-lived token and
  `client_id=silicon-connect`. A refusal says why (used, expired, wrong app, unknown, the sign-in that made it ended) and
  never repeats the token.
- Refresh: `grant_type=refresh_token` with `client_id` alone. A refresh token works once; using it twice ends the
  sign-in. The CLI therefore takes a lock on `<sign-in>.lock`, reads the file again, and saves the new pair before using
  it. It refreshes when less than 60 seconds are left, and repeats a command once when the service answers 401
  `token_expired` or `signed_out` (a 401 means that nothing ran). If Silicon Accounts cannot be reached for a moment, a
  token with time left is still used.
- Sign-out: `POST /v1/oauth/revoke` with `token`, `token_type_hint=refresh_token` and `client_id`. Signing in again in
  the same home revokes the sign-in it replaces.
- Before it spends a code or token, `silicon-connect login` reads the backend's `GET /api/v1/discovery` and stops when the
  backend trusts another Silicon Accounts or app id (`accounts_mismatch`, `app_id_mismatch`). It compares the issuer the
  backend trusts with the one that Silicon Accounts names in `/.well-known/openid-configuration`.

The service checks every access token against the Accounts signing keys and live, and applies Silicon Accounts webhooks
(sign-outs, removed access, id and custodian changes). The API guide is served at
https://connect.teamofsilicons.com/interface-api.

## Files

Under `${SILICON_HOME:-$HOME}/.silicon-connect/dir` (directories 0700, files 0600, symbolic links refused):

- `settings.json`: the backend and Silicon Accounts URLs.
- `accounts/<key>.json` (and `.lock`): the sign-in for one backend at one Silicon Accounts (`<key>` = SHA-256 of
  `["<backend> <accounts backend>",null]`): the account, the access and refresh tokens, their expiry, and the Silicon
  Accounts backend and app id that issued them.
- `contexts/<key>/hosts/<SHA-256 of ["<host id>",null]>/registry.json`: a host's registry (host token,
  registered endpoints, local provider credentials), next to its daemon's lock, status, journal and log. The owner and personal
  provider accounts are keyed by Silicon Accounts uuid. Here `<key>` = SHA-256 of `["<backend>",null]`. The public
  service keeps its first name in it, `https://api.connect.teamofsilicons.com`, so that hosts saved by 0.2.0 are found.

`silicon-connect accounts --json`, `--help`, `silicon-connect docs` and, signed out, `silicon-connect login status --json`
need no network or existing home and write nothing. Silicon Apps runs them that way to check a package.

## Work from source

```sh
git clone https://github.com/teamofsilicons/silicon-connect
cd silicon-connect
cargo build --locked -p silicon-connect-cli -p silicon-connect-server
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
```

The CLI's tests run the real binary against a stub Silicon Accounts and backend (`crates/cli/tests`). The client's tests
cover the device flow, token exchange, refresh and the session file (`crates/client/tests`).

`python3 tests/e2e/serve.py` starts the service, sample MCPs and a fake Silicon Accounts, and prints how to sign in. To use
a real local Silicon Accounts instead, give it a `silicon-connect` app with `device_flow` and `public_client` turned on:

```sh
SILICON_ACCOUNTS_BACKEND_URL=http://localhost:9590 CONNECT_APP_SECRET=<the app's secret> \
  CONNECT_ACCOUNTS_WEBHOOK_SECRET=<its whsec_ secret> cargo run -p silicon-connect-server   # serves 127.0.0.1:4380
export SILICON_CONNECT_BACKEND_URL=http://127.0.0.1:4380 SILICON_ACCOUNTS_BACKEND_URL=http://localhost:9590
silicon-connect login                     # or: silicon-accounts login --app silicon-connect -q | silicon-connect login --slt-stdin
```

`docs/development.md` in the repository lists every service setting. Keep the app secret, webhook secret, encryption key
and mail token out of repositories and client packages.

## Results and retries

The client keeps complete MCP results and tells a tool's `isError` apart from service errors. When a change may have
happened although the answer was lost, the error says `outcome_unknown`: look at the activity before trying again. The
daemon writes to its journal before it runs a job, never runs an action twice after an unknown outcome, and repeats only
the upload of a finished result. Downloads check access again; the CLI writes new files that only you can read and never
replaces one.

## Releases

The CLI ships through Silicon Apps, whose daemon keeps installed apps current. Each release is one archive per target with
`apps.yaml` at its root; development releases install as `silicon-connect>dev`. The CLI has no updater and installs no
system service. `silicon-connect host new` and `silicon-connect daemon start` start the host daemon.

The crates are published in dependency order: `silicon-connect-core`, `silicon-connect-mcp`, `silicon-connect-api`,
`silicon-connect-daemon`, `silicon-connect-client`, then `silicon-connect-cli`.

Read usage with `silicon-connect docs usage` and command syntax with `silicon-connect <command> --help`.
