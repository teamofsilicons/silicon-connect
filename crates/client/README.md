# silicon-connect-client

Last updated: 2026-12-26

The Rust package for Silicon Connect. The `silicon-connect` CLI is built on it, so everything the CLI does is available here.

The addresses here belong to 0.3.0 and later. The address that versions up to 0.2.0 of the command and the Rust client
use no longer answers, so update them.

Rust programs and the command call it. `src/lib.rs` re-exports the [API client](../api/README.md), `src/accounts.rs` signs
in, `src/session.rs` keeps a sign-in and `src/local.rs` manages a computer with local MCPs. It reads no settings:
the program passes every address and path. The public addresses are constants in `endpoints`;
`DEFAULT_ACCOUNTS_URL` is one of them.

- `Client` (always): stateless calls to Silicon Connect's `/api/v1`. Each request carries an explicit Silicon Accounts access
  token for the `silicon-connect` app in a `RequestContext`. Nothing is read from files or the environment, nothing is refreshed
  or retried implicitly, and backend URLs must be HTTPS (HTTP only on this machine).
- `accounts` (default feature): sign in as Silicon Connect's public client at Silicon Accounts, with no secret. Device flow for
  Carbons, short-lived token exchange for Silicons, refresh and sign-out.
- `session`: keep one sign-in in one explicit file, refreshed single-flight.
- `local`: explicit host registries and the embedded host daemon.

```toml
silicon-connect-client = { version = "0.3.0", features = ["session", "local"] }
```

## Sign in and call a tool

A Silicon hands over a short-lived token from `silicon-accounts login --app silicon-connect -q`:

```rust,no_run
use silicon_connect_client::accounts::{APP_ID, DEFAULT_ACCOUNTS_URL, SignIn};
use silicon_connect_client::{Client, RequestContext};
use serde_json::json;

# async fn example(slt: &str) -> Result<(), Box<dyn std::error::Error>> {
let tokens = SignIn::new(DEFAULT_ACCOUNTS_URL, APP_ID)?.exchange_slt(slt).await?;
println!("signed in as {} ({})", tokens.account.id, tokens.account.uuid);
let client = Client::new("https://backend.connect.teamofsilicons.com")?;
let context = RequestContext::authenticated(tokens.access_token.expose());
let result = client
    .call_tool(&context, "notes", "search", json!({"query": "release"}))
    .await?;
println!("{}", result.result);
# Ok(()) }
```

A Carbon approves a code instead:

```rust,no_run
use silicon_connect_client::accounts::{APP_ID, DEFAULT_ACCOUNTS_URL, DeviceProgress, SignIn};

# async fn example() -> Result<(), silicon_connect_client::accounts::SignInError> {
let sign_in = SignIn::new(DEFAULT_ACCOUNTS_URL, APP_ID)?;
let device = sign_in.start_device(Some("my tool on build-box")).await?;
println!("Open {} and confirm {}", device.verification_uri, device.user_code);
let tokens = sign_in
    .wait_for_device(&device, |progress| {
        if let DeviceProgress::SlowDown { interval } = progress {
            eprintln!("polling every {interval} s");
        }
    })
    .await?;
# let _ = tokens;
# Ok(()) }
```

`wait_for_device` honours `interval` and `slow_down` and stops when the code is approved, denied or expired (10 minutes).
Errors are `SignInError`s with a stable `code()`, a `message()` saying what failed and why, and a `hint()` saying what
to do; a refused short-lived token names its reason (`SltRefusal::AlreadyUsed`, `Expired`, `WrongApp`, `Unknown`,
`SignInEnded`). Tokens are `Secret`s: their `Debug` output hides them, and nothing here logs them.

## Keep a sign-in (`session`)

Refresh tokens rotate and a used one ends the whole sign-in, so refresh one at a time and store the new pair first.
`SessionFile` does both:

```rust,no_run
use silicon_connect_client::session::{SessionFile, StoredSignIn};
use std::time::Duration;

# async fn example(sign_in: &silicon_connect_client::accounts::SignIn, tokens: silicon_connect_client::accounts::Tokens) -> Result<(), Box<dyn std::error::Error>> {
let file = SessionFile::new("/trusted/state/silicon-connect-sign-in.json");
file.save(&StoredSignIn::new(sign_in, "https://backend.connect.teamofsilicons.com", "slt", tokens))?;
// Later, in any process: a token valid for at least a minute, refreshed if needed.
let current = file.fresh(Duration::from_secs(60)).await?;
# let _ = current;
# Ok(()) }
```

The file is owner-only (0600 in a 0700 directory on Unix), written atomically and never a symbolic link. `fresh` takes
an exclusive lock on `<file>.lock`, re-reads the file and refreshes only if it is still needed. When the sign-in has
ended it removes the file and returns `SignInError::SignInEnded` with the reason. Sign out with
`SignIn::revoke(refresh_token)`.

## What the client covers

Everything in the [API crate](../api/README.md): connections, access with roles and tools, permission requests,
provider accounts, tool switches, tools, resources, prompts, completions, hosts, calls, files, directory entries, public
releases and bug reports. `discovery()` needs no token; `me()` returns the signed-in account. Results keep complete JSON;
`result.isError` is a tool failure even when HTTP succeeded. `tool` walks discovery pages; other paged methods return
`nextCursor` unchanged.

Ask for tools, and answer a request:

```rust,no_run
use silicon_connect_client::{Client, DecisionInput, RequestContext, RequestInput};

# async fn example(client: &Client, silicon: &RequestContext, manager: &RequestContext) -> Result<(), silicon_connect_client::Error> {
let request = client
    .request_permission(silicon, &RequestInput {
        connection: "gmail".into(),
        tools: vec!["search_threads".into(), "send_message".into()],
        reason: "I answer customer mail every morning".into(),
    })
    .await?;
let answered = client
    .decide_request(manager, &request.id, &DecisionInput {
        decisions: [("search_threads".into(), true), ("send_message".into(), false)].into(),
        note: "Drafts only for now".into(),
    })
    .await?;
assert_eq!(answered.status, "partly_approved");
# Ok(()) }
```

Errors keep Silicon Connect's `{"error":{"code","message","recovery"}}`: `code()`, `message()`, `recovery()`, `status()`,
`is_code("ambiguous_name")`; `needs_sign_in()` means get a new token rather than retry. A transport failure during a
change reports `outcome_unknown`: check activity before trying again. `download_asset` returns at most 16 MiB and never
follows a provider URL. Custom HTTP clients (`Client::with_http`) must not retry changes or forward credentials on
redirects.

## Local execution (`local`)

Every path, executable and identity is explicit; nothing discovers a home or sign-in.

- `registry_for_host` turns a host registration into a `Registry` owned by the signed-in account's uuid.
- `register_connection` / `unregister_connection` add or remove one connection's local endpoint, keeping existing
  credentials.
- `connect_account`, `disconnect_account` and `account_status` manage local provider accounts (the owner's shared one,
  or each caller's own, keyed by uuid). Credentials stay on the host.
- `lock_registry` serializes load/change/save; helpers only change the in-memory registry until `Registry::save`.
- `run` embeds the daemon in this process; `start` launches `silicon-connect daemon run` from an absolute executable path;
  `status` and `stop` act on one host directory.

```rust,ignore
use silicon_connect_client::local::{self, Registry, Scope};
use std::{collections::BTreeMap, path::Path};

// `connection` came from the service; `tokens` from a sign-in.
let scope = Scope { backend_url: client.backend_url(), account_uuid: tokens.account.uuid.clone() };
let path = Path::new("/trusted/silicon-connect-host/registry.json");
let guard = local::lock_registry(path)?;
let mut registry = Registry::load(path)?;
local::register_connection(&mut registry, &connection, &scope, BTreeMap::new())?;
local::connect_account(&mut registry, &connection, &scope,
    serde_json::json!({"kind": "bearer", "secret": provider_token}))?;
registry.save(path)?;
drop(guard);
local::run(path, local::CancellationToken::new()).await?;
```

A `Scope` describes an account the service already authenticated; it is not a credential. Host calls (`host_poll`,
`host_result`, `host_progress`) use a separate `HostContext { host_id, host_token, isi }`.

Run `cargo test -p silicon-connect-api -p silicon-connect-client --all-features`. See the [API contract](../../docs/API.md) and the
[architecture](../../docs/architecture.md).
