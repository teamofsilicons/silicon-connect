# Development

## Checks

```sh
cargo fmt --all --check
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
python3 -m unittest discover -s scripts/tests -p 'test_*.py'    # packaging and catalog scripts
python3 tests/e2e/run.py                                        # the real programs, end to end
python3 scripts/check.py                                        # all of the above and the website
```

Apart from the ones for PostgreSQL, the Rust tests need no database or network. They use temporary SQLite files and small stand-ins for Silicon Accounts, MCP
providers and mail. The `silicon-connect-mcp` transport tests need Python 3 (`CONNECT_TEST_PYTHON=/abs/python3`).

The end-to-end journey runs the real CLI, host daemon and service against a fake Silicon Accounts and sample MCPs on this
machine. [tests/e2e/README.md](../tests/e2e/README.md) describes it, and how to run it with PostgreSQL.

## Run it on this machine

With a fake Silicon Accounts:

```sh
python3 tests/e2e/serve.py        # prints the addresses and how to sign in; Ctrl-C stops everything
```

With a real local Silicon Accounts (its testkit) that has a `silicon-connect` app with `device_flow` and `public_client`:

```sh
CONNECT_TEST_STACK=/path/to/test-stack.json scripts/dev-accounts.sh --build   # service 127.0.0.1:4241, sample MCPs 4242
export SILICON_CONNECT_BACKEND_URL=http://127.0.0.1:4241 SILICON_ACCOUNTS_BACKEND_URL=http://localhost:9590
cargo run -p silicon-connect-cli -- login
scripts/dev-accounts-stop.sh
```

`dev-accounts.sh` can run again at any time. It points the app's webhook at the service, keeps the signing secret in
`.local/dev-accounts/webhook-secret` (0600, never committed) and proves a signed delivery before it reports ready.
`python3 scripts/dev_accounts.py --help` lists its settings. It only talks to a Silicon Accounts on this machine.

The website runs on its own and calls the same API; see [web/README.md](../web/README.md).

## Service settings

`silicon-connect-server` reads its settings from the environment.

| Variable | Purpose |
|---|---|
| `SILICON_ACCOUNTS_BACKEND_URL` | Where the service calls Silicon Accounts. Default `https://backend.accounts.teamofsilicons.com`. With Accounts of your own this is all you set: the issuer of access tokens is read from its `/.well-known/openid-configuration`. |
| `CONNECT_APP_ID`, `CONNECT_APP_SECRET` | The app at Silicon Accounts (default `silicon-connect`) and its secret. The secret is required. It must be the same as the website's `APP_SECRET`: the service checks with it that an answer to a confirmation comes from the website. |
| `CONNECT_ACCOUNTS_WEBHOOK_SECRET` | The `whsec_` secret of the app's webhook. Without it the webhook answers 503. |
| `SILICON_CONNECT_BACKEND_URL`, `SILICON_CONNECT_URL` | The public addresses of the service and the website: OAuth callback, download links, links in Tings. |
| `CONNECT_BIND` | Where it listens. Default `127.0.0.1:4380`. |
| `DATABASE_URL` | PostgreSQL, directly and not through a pooler. A database that is not on this machine always needs TLS and a valid certificate, whatever `sslmode` says. `?sslrootcert=FILE` names a PEM file with the database's own certificate authority. Without `DATABASE_URL` the service uses SQLite in its data directory. |
| `CONNECT_DATABASE_CONNECTIONS` | The most connections one copy opens. Default 5, at least 2: one is for locks and messages. |
| `CONNECT_DATA_DIR` | Data directory, only without `DATABASE_URL`. Default `.local/server`. |
| `CONNECT_MASTER_KEY` | The encryption key, 64 hex characters. Required with `DATABASE_URL`. Otherwise a key is made once in the data directory. |
| `CONNECT_THREADS` | Threads that work on requests. Default 2. |
| `CONNECT_STOP_SECONDS` | The longest time running requests get to finish after `SIGTERM`. Default 590; with SQLite 5, because no other copy answers meanwhile. |
| `CONNECT_ADMINS` | Who runs it: Accounts uuids, separated by commas. They add services, enter the providers' keys and review public releases. |
| `SILICON_ORGANIZATIONS_BACKEND_URL`, `SILICON_CONTACTS_BACKEND_URL`, `SILICON_TING_BACKEND_URL` | Where the service calls Silicon Organizations, Contacts and Ting. Default: the public ones. |
| `SILICON_TING_URL`, `SILICON_APPS_URL` | The pages of Ting and Silicon Apps that it links to. Default: the public ones. |
| `CONNECT_ALLOWED_UPSTREAM_ORIGINS` | Private MCP addresses to allow, separated by commas. For local tests. |
| `POSTMARK_SERVER_TOKEN`, `CONNECT_REPORT_FROM`, `CONNECT_REPORT_TO` | Mail for bug reports: the Postmark token, the sender and the comma-separated recipients. |

Pages are on `<app>.teamofsilicons.com`, backends on `backend.<app>.teamofsilicons.com`. The defaults are in one file per
codebase: `crates/core/src/endpoints.rs` and `web/lib/endpoints.ts`.

**OAuth apps.** Some providers do not register clients automatically. Create one OAuth app per provider with the callback
URL `https://backend.connect.teamofsilicons.com/oauth/callback` (`{SILICON_CONNECT_BACKEND_URL}/oauth/callback` elsewhere) and enter
its ID and secret on the website under Admin, Keys. Everybody can then sign in to that provider without an app of their
own.

**Services.** `crates/server/catalog/services.json` has the services we ship: address, sign-in, permissions and notes.
Admins can change them on the website; a change made there wins over the file. Keep `source_url` when you edit an entry:
the ID of its catalog entry comes from it.

Never use one master key for two deployments, and never lose it: the database cannot be read without it.

With PostgreSQL, run `silicon-connect-server migrate` before `serve`, once for every new version. Then start as many copies
as you like. With SQLite, run one process only; it prepares its file itself.

`/healthz` answers while the program runs. `/readyz` answers 200 when it can take requests, and 503 when its database does
not answer or it is stopping. `/health` also names the version. Logs are one JSON object per line on standard output.

## Silicon Accounts setup

The `silicon-connect` app needs `device_flow` (the CLI's `login`), `public_client` (the CLI has no secret), the website's
`/auth/callback` in `redirect_uris`, and only the profile. Its webhook goes to
`https://backend.connect.teamofsilicons.com/webhooks/accounts`.

## Deploy

The service runs on its own server ([deploy/server/README.md](../deploy/server/README.md)) and the website on Vercel
([deploy/vercel.md](../deploy/vercel.md)). Give the service its secrets through the platform's secret store, never in a
file in this repository, an image or a command line.

## Release the CLI and the crates

The CLI ships through Silicon Apps. `.github/workflows/release.yml` builds and checks one archive per target;
[scripts/README.md](../scripts/README.md) has the commands and the upload steps. Publish the crates in dependency order:
`silicon-connect-core`, `silicon-connect-mcp`, `silicon-connect-api`, `silicon-connect-daemon`, `silicon-connect-client`,
then `silicon-connect-cli`.

Before a public release, install it on a clean machine, sign in as a Carbon and as a Silicon, and make a useful call
through a cloud MCP and a local one.
