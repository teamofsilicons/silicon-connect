# silicon-connect-server

Last updated: 2026-12-26

The backend of Silicon Connect: one Rust program (axum) that stores connections, decides who may use which tools, and
calls MCP servers. The website's own server, the `silicon-connect` command, the daemon on people's computers and other
apps call it over HTTPS. It serves no website. [The architecture guide](../../docs/architecture.md) explains the rules;
this page explains the code.

## How a call runs

`POST /api/v1/connections/{connection}/mcp` is the main request. From start to end:

1. `main.rs` has every route. `auth.rs` takes the bearer, checks its signature, app, issuer and expiry
   (`accounts.rs`), and asks Silicon Accounts whether the sign-in is still live. Every request does this.
2. `execution.rs` finds the connection and works out why the caller may use it (`connections.rs`), then checks the tool
   against the caller's grants and the tool switches. A missing permission answers `permission_required`.
3. It saves the call as `running`, or as `queued` for an MCP on somebody's computer. The same idempotency key returns the
   saved call instead of running it again.
4. An MCP on the internet: the service gets the provider token (`oauth.rs` refreshes it), checks that the address is
   public, opens an MCP session with [`silicon-connect-mcp`](../mcp/README.md), checks all access again and sends the call.
5. An MCP on a computer: the [daemon](../daemon/README.md) there asks for work (`hosts.rs`, `poll`), runs it and sends
   the result back.
6. If the provider asks for a confirmation first, the call waits (`confirmations.rs`). A yes on the website sends it once more
   with the answer.
7. The result is encrypted and saved, and the answer goes out. A lost or late answer is saved as unknown and never
   repeated.
7. After 30 days the input and result are erased (`expiry_worker` in `execution.rs`), or at once when the connection is
   deleted or its provider account disconnected. The record stays for Activity.

## Files in `src`

| File | What it does |
|---|---|
| `main.rs`, `state.rs` | Routes, `serve` and `migrate`, stopping, settings, shared state |
| `copies.rs`, `calls.rs`, `short_lived.rs` | What running copies share: locks and messages, calls that are not over, values for seconds or minutes |
| `auth.rs`, `accounts.rs`, `accounts_webhook.rs` | Who is calling, the cached accounts, signed events from Silicon Accounts |
| `connections.rs`, `requests.rs`, `allowances.rs` | Connections and access, permission requests, a Silicon's allow list |
| `organizations.rs`, `people.rs` | Memberships from Silicon Organizations, the address book from Silicon Contacts |
| `services.rs`, `directory.rs` | Services people connect by name, the public catalog, entries of your own and their release |
| `oauth.rs` | Signing in to a provider such as Google, and keeping its tokens fresh |
| `execution.rs`, `hosts.rs`, `assets.rs` | Calls, computers with a daemon, files in results |
| `confirmations.rs` | Questions a provider asks before it runs a tool, and the answers |
| `ting.rs`, `operations.rs` | Notices through Silicon Ting, bug reports by mail |
| `store.rs`, `database.rs`, `postgres_store.rs`, `identity_store.rs`, `public_ids.rs` | Encrypted records on SQLite or PostgreSQL, and short IDs |

[`catalog`](catalog/README.md) has the services and the community list that are built into the program.

## API

[OpenAPI](../../docs/openapi.yaml) and [the guide](../../docs/API.md). The service also serves them, at `/openapi.yaml`
and `/interface-api`. Outside `/api/v1` there are only `/health`, `/healthz`, `/readyz`, `/webhooks/accounts` and the three
`/oauth/` addresses that providers use.

## Run and test

```sh
python3 tests/e2e/serve.py                 # the service with a fake Silicon Accounts and sample MCPs
cargo test --locked -p silicon-connect-server
python3 tests/e2e/run.py                   # the whole journey with the real programs
```

The PostgreSQL tests, most of them with two copies on one database, are skipped unless you ask for them. They empty the
`connect` schema of the database in `CONNECT_TEST_DATABASE_URL`, whose name must end in `_test`:

```sh
cargo test --locked -p silicon-connect-server postgres_ -- --ignored
```

## Settings and addresses

All settings are environment variables, read once at the start in `state.rs`.
[docs/development.md](../../docs/development.md#service-settings) lists each one. Only `CONNECT_APP_SECRET` is required.
The default addresses of Silicon Accounts, Organizations, Contacts and Ting are in `crates/core/src/endpoints.rs`. How it
runs in production is in [deploy](../../deploy/README.md).

## Data

One SQLite file, `connect.sqlite`, in `CONNECT_DATA_DIR`, or PostgreSQL with `DATABASE_URL`. Records are encrypted with
the master key: `CONNECT_MASTER_KEY`, or `master.key`, which it makes in the data directory. Kinds, IDs, owners, names
and the cached accounts are not encrypted, so that they can be searched.

## Things that surprise people

- With SQLite, run one process only. With PostgreSQL, run `migrate` first and then as many copies as you like
  ([how they work together](../../docs/architecture.md#several-copies)).
- `Store` gives a thread one database connection at a time. Asking for a second one while holding one is an error,
  because it could stop a whole copy.
- When a copy is gone, a call it was running is unknown and stays so. The service never sends it again.
- Without the master key the database is unreadable. A new key does not help.
- If Silicon Accounts cannot be reached, requests are refused. That is on purpose.
- While PostgreSQL does not answer, requests fail and `/readyz` says 503. The program goes on by itself afterwards.
- `docs/API.md` and `docs/openapi.yaml` are built into the program: a change there is a change of the service.
