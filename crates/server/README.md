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
| `main.rs`, `state.rs` | Routes, start and stop, settings, shared state |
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
and `/interface-api`. Outside `/api/v1` there are only `/health`, `/webhooks/accounts` and the three `/oauth/` addresses that
providers use.

## Run and test

```sh
python3 tests/e2e/serve.py                 # the service with a fake Silicon Accounts and sample MCPs
cargo test --locked -p silicon-connect-server
python3 tests/e2e/run.py                   # the whole journey with the real programs
```

The PostgreSQL test is skipped unless you ask for it; see [tests/e2e](../../tests/e2e/README.md).

## Settings and addresses

All settings are environment variables, read once at the start in `state.rs`.
[docs/development.md](../../docs/development.md#service-settings) lists each one. Only `CONNECT_APP_SECRET` is required.
`state.rs` has the default addresses of Silicon Accounts, Organizations, Contacts and Ting. How it runs in production is
in [deploy](../../deploy/README.md).

## Data

One SQLite file, `connect.sqlite`, in `CONNECT_DATA_DIR`, or PostgreSQL with `DATABASE_URL`. Records are encrypted with
the master key: `CONNECT_MASTER_KEY`, or `master.key`, which it makes in the data directory. Kinds, IDs, owners, names
and the cached accounts are not encrypted, so that they can be searched.

## Things that surprise people

- Run one process only. Locks, running calls and cancelling are in memory.
- After a restart, a call that was running is unknown and stays so. The service never sends it again.
- Without the master key the database is unreadable. A new key does not help.
- If Silicon Accounts cannot be reached, requests are refused. That is on purpose.
- Losing PostgreSQL stops the program, so that a second writer can never appear. systemd starts it again.
- `docs/API.md` and `docs/openapi.yaml` are built into the program: a change there is a change of the service.
